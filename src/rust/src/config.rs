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

//! `grip.ini`.
//!
//! A missing file, section or key falls back to its default with a warning;
//! a broken value is a warning too. The old implementation aborted the whole
//! server in these cases.

use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub queue: QueueConfig,
    pub http: HttpConfig,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueConfig {
    /// Most response handlers run per dispatch.
    pub callbacks_per_frame: usize,
    /// Least time between two dispatches.
    pub delay_between_attempts: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpConfig {
    /// Time allowed to resolve the host and open the connection. `None`: no limit.
    pub connect_timeout: Option<Duration>,
    /// How long an idle keep-alive connection is kept for reuse.
    pub pool_idle_timeout: Option<Duration>,
    /// Proxy URL for all requests. `None`: use the `HTTP_PROXY`, `HTTPS_PROXY`
    /// and `NO_PROXY` environment variables (and the system settings on Windows).
    pub proxy: Option<String>,
    pub user_agent: String,
    pub max_redirects: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            queue: QueueConfig {
                callbacks_per_frame: 4,
                delay_between_attempts: Duration::from_micros(33_000),
            },
            http: HttpConfig {
                connect_timeout: Some(Duration::from_secs(30)),
                pool_idle_timeout: Some(Duration::from_secs(4)),
                proxy: None,
                user_agent: concat!("gRIP/", env!("CARGO_PKG_VERSION")).to_owned(),
                max_redirects: 10,
            },
        }
    }
}

impl Config {
    /// Parses `text`. Problems are returned as warnings next to the config,
    /// which falls back to defaults for anything it could not read.
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut cfg = Config::default();
        let mut warnings = Vec::new();
        let mut section = String::new();

        for (lineno, raw) in text.lines().enumerate() {
            let lineno = lineno + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_ascii_lowercase();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warnings.push(format!(
                    "line {lineno}: expected `key = value`, got `{line}`"
                ));
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = unquote(value.trim());
            if let Err(e) = cfg.set(&section, &key, value) {
                warnings.push(format!("line {lineno}: [{section}] {key}: {e}"));
            }
        }
        (cfg, warnings)
    }

    fn set(&mut self, section: &str, key: &str, value: &str) -> Result<(), String> {
        match (section, key) {
            ("queue", "callbacks-per-frame") => {
                let n: usize = parse_num(value)?;
                if n == 0 {
                    return Err("should be at least 1".to_owned());
                }
                self.queue.callbacks_per_frame = n;
            }
            ("queue", "microseconds-delay-between-attempts") => {
                self.queue.delay_between_attempts = Duration::from_micros(parse_num(value)?);
            }
            ("http", "connect-timeout") => self.http.connect_timeout = parse_seconds(value)?,
            ("http", "pool-idle-timeout") => self.http.pool_idle_timeout = parse_seconds(value)?,
            ("http", "proxy") => {
                self.http.proxy = (!value.is_empty()).then(|| value.to_owned());
            }
            ("http", "user-agent") => self.http.user_agent = value.to_owned(),
            ("http", "max-redirects") => self.http.max_redirects = parse_num(value)?,
            _ => return Err("unknown setting, ignored".to_owned()),
        }
        Ok(())
    }
}

fn unquote(v: &str) -> &str {
    v.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(v)
}

fn parse_num<T: std::str::FromStr>(v: &str) -> Result<T, String> {
    v.parse()
        .map_err(|_| format!("`{v}` is not a valid non-negative whole number"))
}

/// Seconds as a decimal number; `0` means "no limit".
fn parse_seconds(v: &str) -> Result<Option<Duration>, String> {
    let secs: f64 = v
        .parse()
        .map_err(|_| format!("`{v}` is not a number of seconds"))?;
    if !secs.is_finite() || secs < 0.0 {
        return Err(format!(
            "`{v}` should be zero or a positive number of seconds"
        ));
    }
    Ok((secs > 0.0).then(|| Duration::from_secs_f64(secs)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_config_parses_without_warnings() {
        let text = include_str!("../../../addons/amxmodx/configs/grip.ini");
        let (cfg, warnings) = Config::parse(text);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn reads_values_and_reports_bad_ones() {
        let (cfg, warnings) = Config::parse(
            "[queue]\ncallbacks-per-frame = 8\nmicroseconds-delay-between-attempts=0\n\
             [http]\nconnect-timeout = 2.5\npool-idle-timeout = 0\nproxy = \"http://p:3128\"\n\
             max-redirects = x\nbogus = 1\nnot a pair\n",
        );
        assert_eq!(cfg.queue.callbacks_per_frame, 8);
        assert_eq!(cfg.queue.delay_between_attempts, Duration::ZERO);
        assert_eq!(cfg.http.connect_timeout, Some(Duration::from_millis(2500)));
        assert_eq!(cfg.http.pool_idle_timeout, None);
        assert_eq!(cfg.http.proxy.as_deref(), Some("http://p:3128"));
        assert_eq!(cfg.http.max_redirects, 10);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
    }
}
