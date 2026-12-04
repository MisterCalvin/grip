/*
 * gRIP
 * Copyright (c) 2018 Alik Aslanyan <cplusplus256@gmail.com>
 * Copyright (c) 2026 MrCalvin
 *
 *
 *    This program is free software; you can redistribute it and/or modify it
 *    under the terms of the GNU General Public License as published by the
 *    Free Software Foundation; either version 3 of the License, or (at
 *    your option) any later version.
 *
 *    This program is distributed in the hope that it will be useful, but
 *    WITHOUT ANY WARRANTY; without even the implied warranty of
 *    MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 *    General Public License for more details.
 *
 *    You should have received a copy of the GNU General Public License
 *    along with this program; if not, write to the Free Software Foundation,
 *    Inc., 59 Temple Place, Suite 330, Boston, MA  02111-1307  USA
 *
 *    In addition, as a special exception, the author gives permission to
 *    link the code of this program with the Half-Life Game Engine ("HL
 *    Engine") and Modified Game Libraries ("MODs") developed by Valve,
 *    L.L.C ("Valve").  You must obey the GNU General Public License in all
 *    respects for all of the code used other than the HL Engine and MODs
 *    from Valve.  If you modify this file, you may extend this exception
 *    to your version of the file, but you are not obligated to do so.  If
 *    you do not wish to do so, delete this exception statement from your
 *    version.
 *
 */

//! The HTTP side: a Tokio runtime with a reqwest client.
//!
//! Requests are spawned on the runtime; when one finishes (or is cancelled,
//! or times out) a [`Completion`] goes into a channel. The main thread drains
//! that channel once per frame and runs the plugin's handler, so nothing
//! here ever calls into AMX Mod X.
//!
//! Host names are resolved by the operating system (`getaddrinfo` on Linux),
//! so `/etc/hosts`, nsswitch and every `resolv.conf` option behave as they do
//! for the rest of the server. gRIP 0.1.x used trust-dns 0.11, whose
//! resolv.conf parser rejected the `trust-ad` option that systemd-resolved
//! writes, which made every request fail on modern Ubuntu and Debian hosts.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::{Method, Url};
use tokio::sync::oneshot;

use crate::Cell;
use crate::config::HttpConfig;

/// What a plugin asked for.
#[derive(Clone, Debug)]
pub struct RequestSpec {
    pub method: Method,
    pub url: Url,
    pub body: Vec<u8>,
    pub headers: HeaderMap,
    pub timeout: Option<Duration>,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// How a request ended. The variants map onto `GripResponseState`.
#[derive(Debug)]
pub enum Outcome {
    Response(Response),
    Error(String),
    Cancelled,
    Timeout,
}

pub struct Completion {
    pub id: Cell,
    /// The session the request belongs to (see `state::State::generation`).
    pub generation: u64,
    pub outcome: Outcome,
}

/// Dropping this cancels the request.
pub type CancelHandle = oneshot::Sender<()>;

pub struct Engine {
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
    config: HttpConfig,
    tx: mpsc::Sender<Completion>,
    rx: mpsc::Receiver<Completion>,
}

impl Engine {
    pub fn new(config: &HttpConfig) -> Result<Engine, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(16)
            .thread_name("grip-http")
            .enable_all()
            .build()
            .map_err(|e| format!("Can't start the HTTP runtime: {e}"))?;
        let client = build_client(config)?;
        let (tx, rx) = mpsc::channel();
        Ok(Engine {
            runtime,
            client,
            config: config.clone(),
            tx,
            rx,
        })
    }

    /// Applies a changed configuration. Requests in flight keep the old client.
    pub fn reconfigure(&mut self, config: &HttpConfig) -> Result<(), String> {
        if *config != self.config {
            self.client = build_client(config)?;
            self.config = config.clone();
        }
        Ok(())
    }

    pub fn submit(&self, id: Cell, generation: u64, spec: RequestSpec) -> CancelHandle {
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.runtime.spawn(async move {
            let outcome = run(client, spec, cancel_rx).await;
            // The receiver only goes away when the engine shuts down.
            let _ = tx.send(Completion {
                id,
                generation,
                outcome,
            });
        });
        cancel_tx
    }

    pub fn try_recv(&self) -> Option<Completion> {
        self.rx.try_recv().ok()
    }

    /// Stops the runtime, giving running requests a moment to wind down.
    pub fn shutdown(self) {
        self.runtime.shutdown_timeout(Duration::from_secs(2));
    }
}

async fn run(client: reqwest::Client, spec: RequestSpec, cancel: oneshot::Receiver<()>) -> Outcome {
    let timeout = spec.timeout;
    let request = async move {
        // Only send a body when there is one. An empty POST or PUT still says
        // `Content-Length: 0` (hyper leaves it out, and some servers answer
        // 411 Length Required); a GET says nothing, as `Content-Length: 0` on
        // a GET upsets other servers.
        let mut builder = client
            .request(spec.method.clone(), spec.url)
            .headers(spec.headers);
        if !spec.body.is_empty() {
            builder = builder.body(spec.body);
        } else if matches!(spec.method, Method::POST | Method::PUT) {
            builder = builder.header(reqwest::header::CONTENT_LENGTH, "0");
        }
        let response = builder.send().await.map_err(describe)?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(describe)?.to_vec();
        Ok::<_, String>(Response { status, body })
    };
    let timed = async move {
        let result = match timeout {
            Some(t) => match tokio::time::timeout(t, request).await {
                Ok(r) => r,
                Err(_) => return Outcome::Timeout,
            },
            None => request.await,
        };
        match result {
            Ok(r) => Outcome::Response(r),
            Err(e) => Outcome::Error(e),
        }
    };
    tokio::select! {
        biased;
        // Fires on an explicit cancel and when the handle is dropped.
        _ = cancel => Outcome::Cancelled,
        outcome = timed => outcome,
    }
}

/// The error with all of its causes, e.g. "error sending request for url
/// (https://x/): client error (Connect): dns error: failed to lookup address
/// information: Name or service not known".
fn describe(e: reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        let s_text = s.to_string();
        if !text.ends_with(&s_text) {
            text.push_str(": ");
            text.push_str(&s_text);
        }
        source = s.source();
    }
    text
}

fn build_client(config: &HttpConfig) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .tls_backend_preconfigured(tls_config()?)
        .user_agent(config.user_agent.clone())
        .redirect(reqwest::redirect::Policy::limited(config.max_redirects))
        .pool_idle_timeout(config.pool_idle_timeout);
    if let Some(t) = config.connect_timeout {
        builder = builder.connect_timeout(t);
    }
    if let Some(proxy) = &config.proxy {
        builder = builder.proxy(
            reqwest::Proxy::all(proxy).map_err(|e| format!("Invalid proxy `{proxy}`: {e}"))?,
        );
    }
    builder
        .build()
        .map_err(|e| format!("Can't create the HTTP client: {}", describe(e)))
}

/// rustls with the ring provider. Trusts Mozilla's root store (bundled, so it
/// works on hosts without a CA bundle) plus the system's certificates (so a
/// private CA installed on the host is honoured).
fn tls_config() -> Result<rustls::ClientConfig, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in rustls_native_certs::load_native_certs().certs {
        // A malformed system certificate should not take the others down.
        let _ = roots.add(cert);
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("Can't set up TLS: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(tls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn client_accepts_our_tls_config() {
        // If reqwest's rustls version ever drifts from ours, the preconfigured
        // TLS is not recognised and building the client fails here.
        build_client(&Config::default().http).expect("client builds");
    }

    #[test]
    fn invalid_proxy_is_reported() {
        let mut cfg = Config::default().http;
        cfg.proxy = Some("::not a url::".to_owned());
        assert!(build_client(&cfg).is_err());
    }
}
