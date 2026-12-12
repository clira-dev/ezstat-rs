//! Tiny blocking client for [EzStat](https://ezstat.dev), a hosted metrics API that is
//! drop-in StatHat compatible. API reference: <https://ezstat.dev/docs>.
//!
//! ```no_run
//! let ez = ezstat::EzStat::new("YOUR_API_KEY");
//! ez.count("signups", 1)?;
//! ez.value("checkout latency ms", 142.0)?;
//! ez.batch(&[
//!     ezstat::BatchItem::count("a", 1),
//!     ezstat::BatchItem::value("b", 1.6),
//! ])?;
//! # Ok::<(), ezstat::Error>(())
//! ```

use std::fmt;
use std::time::Duration;

/// Errors returned by the client.
#[derive(Debug)]
pub enum Error {
    /// The stat name is not 1-128 chars of letters, numbers, spaces, `.`, `_`, `-`.
    InvalidStatName(String),
    /// EzStat rejected the request. `msg` is the `/ez` `msg` field, or the v1 `error` field.
    /// A 200 body with `status: "error"` is also reported here (default `/ez` behaviour).
    Rejected {
        status: u16,
        msg: String,
        body: String,
    },
    /// Network or I/O failure.
    Transport(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidStatName(s) => write!(f, "invalid stat name {s:?}"),
            Error::Rejected { status, msg, body } => {
                if !msg.is_empty() {
                    write!(f, "EzStat {status}: {msg}")
                } else {
                    write!(f, "EzStat {status}: {body}")
                }
            }
            Error::Transport(e) => write!(f, "transport error: {e}"),
        }
    }
}
impl std::error::Error for Error {}

/// One item in a `/ez` JSON batch: `stat`, `count` or `value`, optional `t` and `ikey`.
#[derive(Clone, Debug)]
pub struct BatchItem {
    pub stat: String,
    pub count: Option<u64>,
    pub value: Option<f64>,
    pub t: Option<i64>,
    pub ikey: Option<String>,
}

impl BatchItem {
    /// A counter increment.
    pub fn count(stat: impl Into<String>, count: u64) -> Self {
        Self {
            stat: stat.into(),
            count: Some(count),
            value: None,
            t: None,
            ikey: None,
        }
    }

    /// A value measurement.
    pub fn value(stat: impl Into<String>, value: f64) -> Self {
        Self {
            stat: stat.into(),
            count: None,
            value: Some(value),
            t: None,
            ikey: None,
        }
    }

    /// Unix-seconds timestamp (`t`) for this item.
    pub fn with_t(mut self, t: i64) -> Self {
        self.t = Some(t);
        self
    }

    /// Idempotency key (`ikey`) for this item.
    pub fn with_ikey(mut self, ikey: impl Into<String>) -> Self {
        self.ikey = Some(ikey.into());
        self
    }
}

/// EzStat client.
pub struct EzStat {
    key: String,
    base: String,
    agent: ureq::Agent,
    strict: bool,
}

/// Validate a stat name against EzStat's documented rules.
pub fn valid_stat_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
}

impl EzStat {
    /// New client against `https://api.ezstat.dev`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_base_url(api_key, "https://api.ezstat.dev")
    }

    /// New client against another base URL (tests, proxies).
    pub fn with_base_url(api_key: impl Into<String>, base: &str) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .user_agent(concat!(
                "ezstat-rs/",
                env!("CARGO_PKG_VERSION"),
                " (+https://ezstat.dev)"
            ))
            .build();
        Self {
            key: api_key.into(),
            base: base.trim_end_matches('/').to_string(),
            agent,
            strict: false,
        }
    }

    /// When true, writes send `X-EzStat-Strict: 1` (429 when the datapoint quota is exceeded).
    /// A 200 body with `status: "error"` is treated as a failure either way.
    pub fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    /// Add `count` to a counter stat (created on first write).
    pub fn count(&self, stat: &str, count: u64) -> Result<String, Error> {
        self.ez(stat, &[("count", count.to_string())])
    }

    /// Record a value on a value stat (created on first write).
    pub fn value(&self, stat: &str, value: f64) -> Result<String, Error> {
        self.ez(stat, &[("value", value.to_string())])
    }

    /// POST JSON `{ezkey, data:[{stat, count|value, t?, ikey?}]}`. The batch is all-or-nothing.
    pub fn batch(&self, items: &[BatchItem]) -> Result<String, Error> {
        let mut data = String::from("[");
        for (i, item) in items.iter().enumerate() {
            if !valid_stat_name(&item.stat) {
                return Err(Error::InvalidStatName(item.stat.clone()));
            }
            if item.count.is_none() && item.value.is_none() {
                return Err(Error::InvalidStatName(format!(
                    "{} (needs count or value)",
                    item.stat
                )));
            }
            if i > 0 {
                data.push(',');
            }
            data.push_str(&batch_item_json(item));
        }
        data.push(']');
        let payload = format!(
            "{{\"ezkey\":\"{}\",\"data\":{}}}",
            json_escape(&self.key),
            data
        );
        let mut req = self
            .agent
            .post(&format!("{}/ez", self.base))
            .set("Content-Type", "application/json");
        if self.strict {
            req = req.set("X-EzStat-Strict", "1");
        }
        finish(req.send_string(&payload))
    }

    /// List the account's stats (v1 API, raw JSON text).
    pub fn list_stats(&self) -> Result<String, Error> {
        self.v1("/api/v1/stats")
    }

    fn ez(&self, stat: &str, extra: &[(&str, String)]) -> Result<String, Error> {
        if !valid_stat_name(stat) {
            return Err(Error::InvalidStatName(stat.to_string()));
        }
        let mut form: Vec<(&str, &str)> = vec![("ezkey", &self.key), ("stat", stat)];
        for (k, v) in extra {
            form.push((k, v.as_str()));
        }
        let mut req = self.agent.post(&format!("{}/ez", self.base));
        if self.strict {
            req = req.set("X-EzStat-Strict", "1");
        }
        finish(req.send_form(&form))
    }

    fn v1(&self, path: &str) -> Result<String, Error> {
        let req = self
            .agent
            .get(&format!("{}{}", self.base, path))
            .set("Authorization", &format!("Bearer {}", self.key))
            .set("Accept", "application/json");
        finish(req.call())
    }
}

fn batch_item_json(item: &BatchItem) -> String {
    let mut s = format!("{{\"stat\":\"{}\"", json_escape(&item.stat));
    if let Some(c) = item.count {
        s.push_str(&format!(",\"count\":{c}"));
    }
    if let Some(v) = item.value {
        s.push_str(&format!(",\"value\":{v}"));
    }
    if let Some(t) = item.t {
        s.push_str(&format!(",\"t\":{t}"));
    }
    if let Some(ref ikey) = item.ikey {
        s.push_str(&format!(",\"ikey\":\"{}\"", json_escape(ikey)));
    }
    s.push('}');
    s
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Extract a JSON string or literal field value. Good enough for EzStat's small error bodies.
fn json_field(body: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let bytes = body.as_bytes();
    let mut i = 0;
    while i + pat.len() <= body.len() {
        if let Some(rest) = body[i..].strip_prefix(&pat) {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix(':') {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('"') {
                    let mut out = String::new();
                    let mut chars = rest.chars();
                    while let Some(c) = chars.next() {
                        if c == '\\' {
                            match chars.next() {
                                Some('"') => out.push('"'),
                                Some('\\') => out.push('\\'),
                                Some('n') => out.push('\n'),
                                Some(o) => out.push(o),
                                None => break,
                            }
                        } else if c == '"' {
                            return Some(out);
                        } else {
                            out.push(c);
                        }
                    }
                    return Some(out);
                }
                let end = rest
                    .find([',', '}', ']', ' ', '\n', '\r', '\t'])
                    .unwrap_or(rest.len());
                return Some(rest[..end].to_string());
            }
        }
        i += body[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        let _ = bytes; // keep unused-warning free if any
    }
    None
}

fn status_is_error(body: &str) -> Option<String> {
    let status = json_field(body, "status")?;
    if status == "error" {
        Some(json_field(body, "msg").unwrap_or_default())
    } else {
        None
    }
}

fn message_of(body: &str) -> String {
    json_field(body, "msg")
        .or_else(|| json_field(body, "error"))
        .unwrap_or_default()
}

fn finish(r: Result<ureq::Response, ureq::Error>) -> Result<String, Error> {
    match r {
        Ok(resp) => {
            let status = resp.status();
            let body = resp
                .into_string()
                .map_err(|e| Error::Transport(e.to_string()))?;
            if let Some(msg) = status_is_error(&body) {
                return Err(Error::Rejected { status, msg, body });
            }
            Ok(body)
        }
        Err(ureq::Error::Status(status, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(Error::Rejected {
                status,
                msg: message_of(&body),
                body,
            })
        }
        Err(e) => Err(Error::Transport(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn one_shot(
        status_line: &'static str,
        body: &'static str,
    ) -> (String, thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let h = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap();
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if data.len() >= end + 4 + len || n == 0 {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let req = String::from_utf8_lossy(&data).to_string();
            write!(
                s,
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            req
        });
        (url, h)
    }

    #[test]
    fn names() {
        assert!(valid_stat_name("checkout latency ms"));
        assert!(!valid_stat_name("a&b"));
        assert!(!valid_stat_name(&"x".repeat(129)));
    }

    #[test]
    fn count_sends_ez_form_without_strict_by_default() {
        let (url, h) = one_shot("200 OK", r#"{"status":200,"msg":"ok"}"#);
        let out = EzStat::with_base_url("KEY", &url)
            .count("signups", 2)
            .unwrap();
        let req = h.join().unwrap();
        assert!(out.contains("ok"));
        assert!(req.starts_with("POST /ez "));
        assert!(!req.to_lowercase().contains("x-ezstat-strict"));
        assert!(req.contains("ezkey=KEY&stat=signups&count=2"));
    }

    #[test]
    fn strict_sends_header() {
        let (url, h) = one_shot("200 OK", r#"{"status":200,"msg":"ok"}"#);
        EzStat::with_base_url("KEY", &url)
            .with_strict(true)
            .count("signups", 1)
            .unwrap();
        let req = h.join().unwrap();
        assert!(req.to_lowercase().contains("x-ezstat-strict: 1"));
    }

    #[test]
    fn http_200_status_error_is_rejected_with_msg() {
        let (url, h) = one_shot(
            "200 OK",
            r#"{"status":"error","msg":"datapoint limit reached"}"#,
        );
        let e = EzStat::with_base_url("KEY", &url)
            .count("x", 1)
            .unwrap_err();
        h.join().unwrap();
        match e {
            Error::Rejected {
                status: 200, msg, ..
            } => assert_eq!(msg, "datapoint limit reached"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn batch_posts_json() {
        let (url, h) = one_shot("200 OK", r#"{"status":200,"msg":"ok"}"#);
        EzStat::with_base_url("KEY", &url)
            .batch(&[
                BatchItem::count("a", 1),
                BatchItem::value("b", 1.6)
                    .with_t(1_700_000_000)
                    .with_ikey("id-1"),
            ])
            .unwrap();
        let req = h.join().unwrap();
        assert!(req.starts_with("POST /ez "));
        assert!(req
            .to_lowercase()
            .contains("content-type: application/json"));
        assert!(req.contains(r#"{"ezkey":"KEY","data":[{"stat":"a","count":1},{"stat":"b","value":1.6,"t":1700000000,"ikey":"id-1"}]}"#));
    }

    #[test]
    fn empty_batch_error_and_429() {
        let (url, h) = one_shot("200 OK", r#"{"status":"error","msg":"empty data array"}"#);
        let e = EzStat::with_base_url("KEY", &url).batch(&[]).unwrap_err();
        h.join().unwrap();
        match e {
            Error::Rejected {
                status: 200, msg, ..
            } => assert_eq!(msg, "empty data array"),
            other => panic!("unexpected {other:?}"),
        }

        let (url, h) = one_shot(
            "429 Too Many Requests",
            r#"{"status":"error","msg":"datapoint limit reached"}"#,
        );
        let e = EzStat::with_base_url("KEY", &url)
            .with_strict(true)
            .value("x", 1.5)
            .unwrap_err();
        h.join().unwrap();
        match e {
            Error::Rejected {
                status: 429, msg, ..
            } => assert_eq!(msg, "datapoint limit reached"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
