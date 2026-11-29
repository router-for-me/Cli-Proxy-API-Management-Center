//! Management API and data layer for the Rune UI.
//!
//! This module is deliberately self-contained: it depends on `serde`, `serde_json`,
//! `serde_yaml`, `chrono`, `thiserror`, `base64`, `urlencoding` and the platform transport
//! (`web-sys` fetch on `wasm32`, `reqwest` elsewhere), and never on the UI framework or the
//! application state. Views consume normalized types from [`types`] and call the async helpers
//! in the domain modules with an [`http::ApiClient`].
//!
//! Contract rules (mirrors the React client in `src/services/api/`):
//! - Every management operation goes through `/v8/management` and the v8 configuration layout.
//!   There are no v0 data fallbacks and no legacy config adapters.
//! - `/v1/models` is the public model list and is addressed from the server root.
//! - Plugin resources keep the paths the backend declares.
//! - The only v0 touchpoint is [`http::probe_legacy_backend`], used solely after a v8 login 404
//!   to explain that the backend is outdated.

pub mod bundle;
pub mod config;
pub mod http;
pub mod logs;
pub mod plugins;
pub mod providers;
pub mod quota_providers;
pub mod quotas;
pub mod routing;
pub mod types;
pub mod usage;

pub use http::{ApiClient, ApiError, ClientEvent, ConnectionGuard};
pub use types::*;

/// Small JSON helpers shared by the normalizers. They mirror the defensive `isRecord`,
/// `readText` and `num` helpers of the TypeScript layer: untrusted values are narrowed, never
/// trusted.
pub(crate) mod json {
    use serde_json::{Map, Value};

    pub fn record(value: &Value) -> Option<&Map<String, Value>> {
        value.as_object()
    }

    /// Finite number or 0 (`num` in `usageHistory.ts`). Strings are not coerced.
    pub fn num(value: Option<&Value>) -> f64 {
        match value {
            Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(0.0),
            _ => 0.0,
        }
    }

    /// Integer from a number or an integer-looking string (`readInteger` in `routing.ts`).
    pub fn integer(value: Option<&Value>) -> Option<i64> {
        match value? {
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Some(i)
                } else {
                    let f = n.as_f64()?;
                    (f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15).then_some(f as i64)
                }
            }
            Value::String(s) => {
                let t = s.trim();
                let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    t.parse().ok()
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Trimmed string or empty (`readText`).
    pub fn text(value: Option<&Value>) -> String {
        match value {
            Some(Value::String(s)) => s.trim().to_string(),
            _ => String::new(),
        }
    }

    /// Trimmed, non-empty string.
    pub fn opt_text(value: Option<&Value>) -> Option<String> {
        let t = text(value);
        (!t.is_empty()).then_some(t)
    }

    /// `true`, or the string `"true"` (case-insensitive).
    pub fn flag(value: Option<&Value>) -> bool {
        match value {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
            _ => false,
        }
    }

    pub fn string_list(value: Option<&Value>) -> Vec<String> {
        match value {
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| text(Some(v)))
                .filter(|s| !s.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// `readPath`: descend through objects only.
    pub fn path<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
        keys.iter()
            .try_fold(root, |value, key| value.as_object()?.get(*key))
    }

    /// Unix seconds from a number, a numeric string or an RFC 3339 date (`unixSecondsFromValue`).
    pub fn unix_seconds(value: Option<&Value>) -> i64 {
        match value {
            Some(Value::Number(n)) => n
                .as_f64()
                .filter(|v| v.is_finite())
                .map(|v| v as i64)
                .unwrap_or(0),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    return 0;
                }
                if let Ok(v) = t.parse::<f64>() {
                    return if v.is_finite() { v as i64 } else { 0 };
                }
                chrono::DateTime::parse_from_rfc3339(t)
                    .map(|d| d.timestamp())
                    .unwrap_or(0)
            }
            _ => 0,
        }
    }

    /// Unix milliseconds from an RFC 3339 string or a unix seconds/milliseconds number.
    pub fn timestamp_ms(value: Option<&Value>) -> Option<i64> {
        match value? {
            Value::Number(n) => {
                let v = n.as_f64().filter(|v| v.is_finite() && *v > 0.0)?;
                // Heuristic shared with the quota UI: values below 1e12 are seconds.
                Some(if v < 1.0e12 {
                    (v * 1000.0) as i64
                } else {
                    v as i64
                })
            }
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    return None;
                }
                if let Ok(v) = t.parse::<f64>() {
                    return timestamp_ms(Some(&serde_json::json!(v)));
                }
                chrono::DateTime::parse_from_rfc3339(t)
                    .ok()
                    .map(|d| d.timestamp_millis())
            }
            _ => None,
        }
    }
}

/// Minimal executor for tests: every mock future in this crate resolves without waking.
#[cfg(test)]
pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Waker};

    let mut cx = Context::from_waker(Waker::noop());
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
    }
}
