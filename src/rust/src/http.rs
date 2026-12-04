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

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderMap};
use reqwest::{Method, Url};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use crate::Cell;
use crate::config::HttpConfig;
use crate::json::{DetachedTree, parse_detached};

/// A request body: bytes held in memory, a file that is streamed from disk
/// when the request is sent (so a large upload never sits in memory), or a
/// form.
#[derive(Clone, Debug)]
pub enum Body {
    Bytes(Vec<u8>),
    File(PathBuf),
    Form(Form),
}

/// An HTML-style form. URL-encoded (`application/x-www-form-urlencoded`,
/// what PHP's `$_POST` reads) unless `multipart`, which is
/// `multipart/form-data` and the only kind that can carry files.
#[derive(Clone, Debug, Default)]
pub struct Form {
    pub multipart: bool,
    pub parts: Vec<FormPart>,
}

#[derive(Clone, Debug)]
pub enum FormPart {
    Field {
        name: String,
        value: String,
    },
    /// Streamed from disk when the request is sent.
    File {
        name: String,
        path: PathBuf,
        filename: String,
        content_type: String,
    },
}

impl Form {
    fn urlencoded(&self) -> String {
        let mut out = form_urlencoded::Serializer::new(String::new());
        for part in &self.parts {
            if let FormPart::Field { name, value } = part {
                out.append_pair(name, value);
            }
        }
        out.finish()
    }

    async fn multipart(self) -> Result<reqwest::multipart::Form, String> {
        let mut form = reqwest::multipart::Form::new();
        for part in self.parts {
            form = match part {
                FormPart::Field { name, value } => form.text(name, value),
                FormPart::File {
                    name,
                    path,
                    filename,
                    content_type,
                } => {
                    let (body, length) = open_stream(&path).await?;
                    let part = reqwest::multipart::Part::stream_with_length(body, length)
                        .file_name(filename)
                        .mime_str(&content_type)
                        .map_err(|e| format!("Invalid content type `{content_type}`: {e}"))?;
                    form.part(name, part)
                }
            };
        }
        Ok(form)
    }
}

/// A file as a streaming request body, with its length.
async fn open_stream(path: &Path) -> Result<(reqwest::Body, u64), String> {
    let cant_read = |e: std::io::Error| format!("Can't read {}: {e}", path.display());
    let file = tokio::fs::File::open(path).await.map_err(cant_read)?;
    let length = file.metadata().await.map_err(cant_read)?.len();
    let stream = tokio_util::io::ReaderStream::new(file);
    Ok((reqwest::Body::wrap_stream(stream), length))
}

impl Body {
    pub fn empty() -> Body {
        Body::Bytes(Vec::new())
    }
}

/// What a plugin asked for.
#[derive(Clone, Debug)]
pub struct RequestSpec {
    pub method: Method,
    pub url: Url,
    pub body: Body,
    pub headers: HeaderMap,
    pub timeout: Option<Duration>,
    /// Stream a successful (2xx) response body into this file instead of
    /// keeping it in memory.
    pub save_to: Option<PathBuf>,
    /// Parse the response body as JSON on a worker thread.
    pub parse_json: bool,
}

/// JSON parsed off the main thread, waiting for the plugin to ask for it.
/// Taken by the first `grip_json_parse_response_body`; later calls parse the
/// body again.
pub type Parsed = RefCell<Option<Result<DetachedTree, String>>>;

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// Empty when the body was saved to a file.
    pub body: Vec<u8>,
    pub parsed: Parsed,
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
        let client = self.client.clone();
        self.spawn(id, generation, move |cancel| run(client, id, spec, cancel))
    }

    /// Reads a file and parses it as JSON on a worker thread. It completes
    /// like a request whose response body is the file (status 0).
    pub fn submit_parse_file(&self, id: Cell, generation: u64, path: PathBuf) -> CancelHandle {
        self.spawn(id, generation, move |cancel| async move {
            let job = tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&path)
                    .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
                let parsed = parse_detached(&bytes);
                Ok::<_, String>((bytes, parsed))
            });
            tokio::select! {
                biased;
                _ = cancel => Outcome::Cancelled,
                result = job => match result {
                    Ok(Ok((body, parsed))) => Outcome::Response(Response {
                        status: 0,
                        body,
                        parsed: RefCell::new(Some(parsed)),
                    }),
                    Ok(Err(e)) => Outcome::Error(e),
                    Err(e) => Outcome::Error(format!("gRIP internal error: {e}")),
                },
            }
        })
    }

    /// Runs `work` on the runtime and sends its outcome to the main thread.
    fn spawn<F, Fut>(&self, id: Cell, generation: u64, work: F) -> CancelHandle
    where
        F: FnOnce(oneshot::Receiver<()>) -> Fut,
        Fut: std::future::Future<Output = Outcome> + Send + 'static,
    {
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let tx = self.tx.clone();
        let work = work(cancel_rx);
        self.runtime.spawn(async move {
            let outcome = work.await;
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

/// Deletes a partly written download unless it was completed. Runs when the
/// request future is dropped too, so a cancel or timeout leaves nothing behind.
struct PartFile {
    path: PathBuf,
    keep: bool,
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// `maps/de_dust.bsp` -> `maps/de_dust.bsp.grip-12.part`, next to the target
/// so the final rename never crosses file systems.
fn part_path(dest: &Path, id: Cell) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(format!(".grip-{id}.part"));
    PathBuf::from(name)
}

/// Streams the body into `dest` through a temporary file, then renames it
/// over `dest`: the target is either untouched or complete.
async fn save_body(mut response: reqwest::Response, dest: &Path, id: Cell) -> Result<(), String> {
    let mut part = PartFile {
        path: part_path(dest, id),
        keep: false,
    };
    let io = |e: std::io::Error| format!("Can't write {}: {e}", part.path.display());
    let mut file = tokio::fs::File::create(&part.path).await.map_err(io)?;
    while let Some(chunk) = response.chunk().await.map_err(describe)? {
        file.write_all(&chunk).await.map_err(io)?;
    }
    file.flush().await.map_err(io)?;
    drop(file);
    tokio::fs::rename(&part.path, dest)
        .await
        .map_err(|e| format!("Can't replace {}: {e}", dest.display()))?;
    part.keep = true;
    Ok(())
}

async fn run(
    client: reqwest::Client,
    id: Cell,
    spec: RequestSpec,
    cancel: oneshot::Receiver<()>,
) -> Outcome {
    let timeout = spec.timeout;
    let request = async move {
        let mut headers = spec.headers;
        if matches!(spec.body, Body::Form(_)) {
            // The form sets its own; a multipart one must name its boundary.
            headers.remove(CONTENT_TYPE);
        }
        let mut builder = client
            .request(spec.method.clone(), spec.url)
            .headers(headers);
        // Only send a body when there is one. An empty POST or PUT still says
        // `Content-Length: 0` (hyper leaves it out, and some servers answer
        // 411 Length Required); a GET says nothing, as `Content-Length: 0` on
        // a GET upsets other servers.
        let has_body = match spec.body {
            Body::Bytes(bytes) if !bytes.is_empty() => {
                builder = builder.body(bytes);
                true
            }
            Body::Bytes(_) => false,
            Body::File(path) => {
                let (body, length) = open_stream(&path).await?;
                builder = builder.header(CONTENT_LENGTH, length).body(body);
                true
            }
            Body::Form(form) if form.multipart => {
                // Every part's length is known, so reqwest sends a
                // Content-Length rather than a chunked body.
                builder = builder.multipart(form.multipart().await?);
                true
            }
            Body::Form(form) => {
                builder = builder
                    .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(form.urlencoded());
                true
            }
        };
        if !has_body && matches!(spec.method, Method::POST | Method::PUT) {
            builder = builder.header(CONTENT_LENGTH, "0");
        }

        let response = builder.send().await.map_err(describe)?;
        let status = response.status();
        let body = match &spec.save_to {
            Some(dest) if status.is_success() => {
                save_body(response, dest, id).await?;
                Vec::new()
            }
            _ => response.bytes().await.map_err(describe)?.to_vec(),
        };
        // Parsing a large body takes long enough to stall an HTTP worker, so
        // it gets a blocking thread of its own.
        let (body, parsed) = if spec.parse_json && !body.is_empty() {
            tokio::task::spawn_blocking(move || {
                let parsed = parse_detached(&body);
                (body, Some(parsed))
            })
            .await
            .map_err(|e| format!("gRIP internal error: {e}"))?
        } else {
            (body, None)
        };
        Ok::<_, String>(Response {
            status: status.as_u16(),
            body,
            parsed: RefCell::new(parsed),
        })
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
