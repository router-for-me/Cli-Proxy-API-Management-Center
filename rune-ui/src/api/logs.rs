//! Logs: cursor-based incremental fetch, a structured line parser, a fixed-capacity ring
//! buffer, and error-log files. Mirrors `services/api/logs.ts` and
//! `features/logs/model/{logBuffer,logParsing}.ts`.

use serde_json::Value;

use super::http::{ApiClient, ApiError, ApiRequest, LOGS_TIMEOUT_MS, encode_segment};
use super::json::{flag, unix_seconds};
use super::types::{ErrorLogFile, LogEntry, LogLevel, LogsResponse};

/// Lines per page and default ring capacity (`LOG_PAGE_SIZE`).
pub const LOG_PAGE_SIZE: u32 = 10_000;
pub const DEFAULT_LOG_CAPACITY: usize = 10_000;

const HTTP_METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "HEAD"];

/* ------------------------------------------------------------------------------------------ */
/* API                                                                                          */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogsQuery {
    pub after: Option<i64>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// `buildLogsQuery`: a page after `cursor`, or the newest page without one.
pub fn build_logs_query(cursor: Option<&str>) -> LogsQuery {
    LogsQuery {
        after: None,
        cursor: cursor.filter(|c| !c.is_empty()).map(str::to_string),
        limit: Some(LOG_PAGE_SIZE),
    }
}

pub async fn fetch_logs(client: &ApiClient, query: &LogsQuery) -> Result<LogsResponse, ApiError> {
    let request = ApiRequest::get("/observability/logs")
        .query_opt("after", query.after)
        .query_opt("cursor", query.cursor.as_deref())
        .query_opt("limit", query.limit)
        .timeout(LOGS_TIMEOUT_MS);
    Ok(normalize_logs_response(&client.send_json(request).await?))
}

pub async fn clear_logs(client: &ApiClient) -> Result<(), ApiError> {
    client.delete("/observability/logs").await.map(|_| ())
}

pub async fn fetch_error_logs(client: &ApiClient) -> Result<Vec<ErrorLogFile>, ApiError> {
    let request = ApiRequest::get("/observability/logs/errors").timeout(LOGS_TIMEOUT_MS);
    Ok(normalize_error_logs(&client.send_json(request).await?))
}

/// Download one error log as text. Successful bodies are never interpreted as API errors.
pub async fn download_error_log(client: &ApiClient, name: &str) -> Result<String, ApiError> {
    let path = format!("/observability/logs/errors/{}", encode_segment(name));
    Ok(client
        .send(ApiRequest::get(&path).timeout(LOGS_TIMEOUT_MS))
        .await?
        .body)
}

pub async fn download_request_log(client: &ApiClient, id: &str) -> Result<String, ApiError> {
    let path = format!("/observability/logs/requests/{}", encode_segment(id));
    Ok(client
        .send(ApiRequest::get(&path).timeout(LOGS_TIMEOUT_MS))
        .await?
        .body)
}

/// Logging to file is off: the page should explain that instead of showing an error.
pub fn is_logging_to_file_disabled(error: &ApiError) -> bool {
    match error {
        ApiError::Http {
            status: 400,
            message,
            body,
            ..
        } => {
            message.contains("logging to file disabled")
                || body.contains("logging to file disabled")
        }
        _ => false,
    }
}

pub fn normalize_logs_response(data: &Value) -> LogsResponse {
    let Some(r) = data.as_object() else {
        return LogsResponse::default();
    };
    let lines = r
        .get("lines")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let latest = unix_seconds(r.get("latest-timestamp"));
    LogsResponse {
        lines,
        latest_after: (latest > 0).then_some(latest),
        // An explicit empty cursor clears the previous cursor after a reset.
        next_cursor: r
            .get("next-cursor")
            .and_then(Value::as_str)
            .map(str::to_string),
        cursor_reset: flag(r.get("cursor-reset")),
    }
}

pub fn normalize_error_logs(data: &Value) -> Vec<ErrorLogFile> {
    let Some(files) = data.get("files").and_then(Value::as_array) else {
        return Vec::new();
    };
    files
        .iter()
        .filter_map(|f| {
            let r = f.as_object()?;
            let name = r.get("name")?.as_str()?;
            if name.trim().is_empty() {
                return None;
            }
            let size = r
                .get("size")
                .and_then(Value::as_f64)
                .filter(|s| s.is_finite() && *s >= 0.0)
                .map(|s| s as u64);
            let modified = unix_seconds(r.get("modified"));
            Some(ErrorLogFile {
                name: name.to_string(),
                size,
                modified: (modified != 0).then_some(modified),
            })
        })
        .collect()
}

/* ------------------------------------------------------------------------------------------ */
/* Ring buffer                                                                                  */
/* ------------------------------------------------------------------------------------------ */

/// Fixed-capacity FIFO with O(1) push: once full, each push overwrites the oldest entry.
#[derive(Debug, Clone)]
pub struct LogRingBuffer<T> {
    items: Vec<T>,
    /// Index of the oldest item once the buffer has wrapped.
    head: usize,
    capacity: usize,
    total_pushed: u64,
}

impl<T> LogRingBuffer<T> {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            items: Vec::with_capacity(capacity.min(DEFAULT_LOG_CAPACITY)),
            head: 0,
            capacity,
            total_pushed: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.items.len() == self.capacity
    }

    /// Items pushed since creation or the last clear.
    pub fn total_pushed(&self) -> u64 {
        self.total_pushed
    }

    /// Items overwritten because the buffer was full.
    pub fn evicted(&self) -> u64 {
        self.total_pushed - self.items.len() as u64
    }

    /// Push one item; returns the evicted oldest item when full.
    pub fn push(&mut self, item: T) -> Option<T> {
        self.total_pushed += 1;
        if self.items.len() < self.capacity {
            self.items.push(item);
            None
        } else {
            let old = std::mem::replace(&mut self.items[self.head], item);
            self.head = (self.head + 1) % self.capacity;
            Some(old)
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.head = 0;
        self.total_pushed = 0;
    }

    /// Oldest first.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.items.len() {
            return None;
        }
        self.items.get((self.head + index) % self.items.len())
    }

    pub fn last(&self) -> Option<&T> {
        self.items.len().checked_sub(1).and_then(|i| self.get(i))
    }

    /// Oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + '_ {
        let (newer, older) = self.items.split_at(self.head);
        older.iter().chain(newer.iter())
    }

    /// The newest `count` items, oldest first (for a tail view).
    pub fn tail(&self, count: usize) -> impl Iterator<Item = &T> + '_ {
        self.iter().skip(self.len().saturating_sub(count))
    }
}

impl<T> Default for LogRingBuffer<T> {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_CAPACITY)
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Stream state                                                                                 */
/* ------------------------------------------------------------------------------------------ */

/// What one page did to the stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogPageOutcome {
    pub appended: usize,
    /// The buffer was replaced (no cursor was sent, or the backend reset it).
    pub replaced: bool,
    /// The backend signalled `cursor-reset` (log rotation): show a "logs were reset" note.
    pub cursor_reset: bool,
    /// Another page is waiting (`shouldCatchUp`): read again soon.
    pub catch_up: bool,
}

/// Incremental log stream: cursor plus parsed entries (`applyLogPage`).
#[derive(Debug, Clone, Default)]
pub struct LogStream {
    pub buffer: LogRingBuffer<LogEntry>,
    pub cursor: Option<String>,
    pub latest_after: Option<i64>,
    next_id: u64,
}

impl LogStream {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buffer: LogRingBuffer::new(capacity),
            ..Default::default()
        }
    }

    pub fn next_query(&self) -> LogsQuery {
        build_logs_query(self.cursor.as_deref())
    }

    /// Apply a page fetched with `requested_cursor` (the cursor of [`Self::next_query`]).
    /// Pages after a cursor append; a first page or a reset replaces the buffer.
    pub fn apply_page(
        &mut self,
        response: &LogsResponse,
        requested_cursor: Option<&str>,
    ) -> LogPageOutcome {
        let requested = requested_cursor.filter(|c| !c.is_empty());
        let append = requested.is_some() && !response.cursor_reset;
        if !append {
            self.buffer.clear();
        }
        for line in &response.lines {
            let mut entry = parse_log_line(line);
            entry.id = self.next_id;
            self.next_id += 1;
            self.buffer.push(entry);
        }
        self.cursor = response.next_cursor.clone().filter(|c| !c.is_empty());
        if response.latest_after.is_some() {
            self.latest_after = response.latest_after;
        }
        let catch_up = match (requested, response.next_cursor.as_deref()) {
            (Some(req), Some(next)) => {
                !next.is_empty()
                    && next != req
                    && !response.cursor_reset
                    && response.lines.len() >= LOG_PAGE_SIZE as usize
            }
            _ => false,
        };
        LogPageOutcome {
            appended: response.lines.len(),
            replaced: !append,
            cursor_reset: response.cursor_reset,
            catch_up,
        }
    }

    /// Fetch and apply the next page.
    pub async fn poll(&mut self, client: &ApiClient) -> Result<LogPageOutcome, ApiError> {
        let query = self.next_query();
        let response = fetch_logs(client, &query).await?;
        Ok(self.apply_page(&response, query.cursor.as_deref()))
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Line parser                                                                                  */
/* ------------------------------------------------------------------------------------------ */

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `[?YYYY-MM-DD[ T]HH:MM:SS(.fff)?]?` at the start of `s`.
fn take_timestamp(s: &str) -> Option<(String, &str)> {
    let bracket = s.starts_with('[');
    let body = if bracket { &s[1..] } else { s };
    let b = body.as_bytes();
    if b.len() < 19 {
        return None;
    }
    // Check bytes only: slicing `body` before the shape is known to be ASCII would panic on a
    // multi-byte UTF-8 character straddling one of the slice boundaries.
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(u8::is_ascii_digit);
    let shape_ok = digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && (b[10] == b' ' || b[10] == b'T')
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19);
    if !shape_ok {
        return None;
    }
    let mut end = 19;
    if b.len() > 20 && b[19] == b'.' {
        let frac = b[20..]
            .iter()
            .take(3)
            .take_while(|c| c.is_ascii_digit())
            .count();
        if frac > 0 {
            end = 20 + frac;
        }
    }
    let ts = body[..end].to_string();
    let mut rest = &body[end..];
    if bracket {
        rest = rest.strip_prefix(']').unwrap_or(rest);
    }
    Some((ts, rest.trim_start()))
}

fn take_bracketed(s: &str) -> Option<(&str, &str)> {
    let inner = s.strip_prefix('[')?;
    let end = inner.find(']')?;
    Some((&inner[..end], inner[end + 1..].trim_start()))
}

fn is_short_request_id(s: &str) -> bool {
    s.len() == 8 && (s.bytes().all(|b| b.is_ascii_hexdigit()) || s == "--------")
}

fn level_from(word: &str) -> Option<LogLevel> {
    match word.trim().to_ascii_lowercase().as_str() {
        "trace" => Some(LogLevel::Trace),
        "debug" => Some(LogLevel::Debug),
        "info" => Some(LogLevel::Info),
        "warn" | "warning" => Some(LogLevel::Warn),
        "error" => Some(LogLevel::Error),
        "fatal" | "panic" => Some(LogLevel::Fatal),
        _ => None,
    }
}

fn has_word(haystack: &str, word: &str) -> bool {
    haystack.match_indices(word).any(|(i, _)| {
        let before = haystack[..i].chars().next_back();
        let after = haystack[i + word.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

fn infer_level(line: &str) -> Option<LogLevel> {
    let lower = line.to_lowercase();
    if has_word(&lower, "fatal") || has_word(&lower, "panic") {
        Some(LogLevel::Fatal)
    } else if has_word(&lower, "error") {
        Some(LogLevel::Error)
    } else if has_word(&lower, "warn") || has_word(&lower, "warning") || line.contains("警告") {
        Some(LogLevel::Warn)
    } else if has_word(&lower, "info") {
        Some(LogLevel::Info)
    } else if has_word(&lower, "debug") {
        Some(LogLevel::Debug)
    } else if has_word(&lower, "trace") {
        Some(LogLevel::Trace)
    } else {
        None
    }
}

/// Pipes inside quoted request paths are not field separators.
fn split_segments(text: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '|' if !quoted => {
                segments.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    segments.push(text[start..].trim());
    segments
}

/// Parse a Go-style duration (`1.5ms`, `2m3.1s`, `850µs`) into milliseconds.
pub fn parse_duration_ms(text: &str) -> Option<f64> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    let mut total = 0.0;
    let mut rest = s;
    let mut parsed_any = false;
    while !rest.is_empty() {
        let num_len = rest
            .char_indices()
            .find(|(_, c)| !(c.is_ascii_digit() || *c == '.'))
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        if num_len == 0 {
            return None;
        }
        let value: f64 = rest[..num_len].parse().ok()?;
        rest = rest[num_len..].trim_start();
        let (factor, unit_len) = if rest.starts_with("ns") {
            (1e-6, 2)
        } else if rest.starts_with("µs") {
            (1e-3, "µs".len())
        } else if rest.starts_with("us") {
            (1e-3, 2)
        } else if rest.starts_with("ms") {
            (1.0, 2)
        } else if rest.starts_with('s') {
            (1000.0, 1)
        } else if rest.starts_with('m') {
            (60_000.0, 1)
        } else if rest.starts_with('h') {
            (3_600_000.0, 1)
        } else {
            return None;
        };
        total += value * factor;
        rest = rest[unit_len..].trim_start();
        parsed_any = true;
    }
    parsed_any.then_some(total)
}

fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && is_digits(p)
                && p.parse::<u16>().is_ok_and(|v| v <= 255)
        })
}

fn is_ipv6(s: &str) -> bool {
    let colons = s.matches(':').count();
    colons >= 2
        && s.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
        && (s.contains("::") || s.split(':').count() == 8)
}

fn status_from(s: &str) -> Option<u16> {
    let t = s.trim();
    (t.len() == 3 && is_digits(t))
        .then(|| t.parse::<u16>().ok())
        .flatten()
        .filter(|c| (100..=599).contains(c))
}

/// `METHOD /path` or `METHOD "/path"` anywhere in `text`.
fn method_and_path(text: &str) -> Option<(String, Option<String>)> {
    for token_start in text.char_indices().filter_map(|(i, _)| {
        let prev = text[..i].chars().next_back();
        (!prev.is_some_and(|c| c.is_ascii_alphanumeric())).then_some(i)
    }) {
        let rest = &text[token_start..];
        for method in HTTP_METHODS {
            if let Some(after) = rest.strip_prefix(method) {
                if after
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
                {
                    continue;
                }
                let after = after.trim_start();
                let path = if let Some(q) = after.strip_prefix('"') {
                    q.find('"').map(|e| q[..e].to_string())
                } else if after.starts_with('/') {
                    Some(
                        after
                            .split_whitespace()
                            .next()
                            .unwrap_or_default()
                            .to_string(),
                    )
                } else {
                    None
                };
                return Some((method.to_string(), path));
            }
        }
    }
    None
}

/// `key=value` / `key="quoted value"` / `key: value` pairs.
fn key_values(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Find a key start.
        if !(bytes[i].is_ascii_alphabetic())
            || (i > 0
                && (bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'-'))
        {
            i += 1;
            continue;
        }
        let key_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
        {
            i += 1;
        }
        let key = &text[key_start..i];
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        let value = if i < bytes.len() && bytes[i] == b'"' {
            let start = i + 1;
            let end = text[start..]
                .find('"')
                .map(|e| start + e)
                .unwrap_or(text.len());
            i = (end + 1).min(text.len());
            &text[start..end]
        } else {
            let start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'|'
                && bytes[i] != b','
            {
                i += 1;
            }
            &text[start..i]
        };
        out.push((key.to_ascii_lowercase(), value.to_string()));
    }
    out
}

fn parse_count(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

/// Parse one raw line into a [`LogEntry`] (the `parseLogLine` heuristics, plus model, client,
/// account, provider, token and latency key/value fields when present).
pub fn parse_log_line(raw: &str) -> LogEntry {
    let mut entry = LogEntry {
        raw: raw.to_string(),
        ..Default::default()
    };
    let mut rest = raw.trim();

    if let Some((ts, after)) = take_timestamp(rest) {
        entry.timestamp = Some(ts);
        rest = after;
    }
    if let Some((id, after)) = take_bracketed(rest).filter(|(id, _)| is_short_request_id(id)) {
        if id != "--------" {
            entry.request_id = Some(id.to_string());
        }
        rest = after;
    }
    // Level: `[info]`, `info`, `INFO ` at the front.
    let level_word = if let Some((inner, after)) = take_bracketed(rest) {
        level_from(inner).map(|l| (l, after))
    } else {
        let word_end = rest
            .find(|c: char| c.is_whitespace() || c == '[')
            .unwrap_or(rest.len());
        level_from(&rest[..word_end]).map(|l| (l, rest[word_end..].trim_start()))
    };
    if let Some((level, after)) = level_word {
        entry.level = Some(level);
        rest = after;
    }
    if let Some((src, after)) =
        take_bracketed(rest).filter(|(s, _)| s.contains(".go:") && !s.contains(' '))
    {
        entry.source = Some(src.to_string());
        rest = after;
    }

    let mut message_parts: Vec<&str> = Vec::new();
    if rest.contains('|') {
        for segment in split_segments(rest) {
            if segment.is_empty() {
                continue;
            }
            if let Some(gin) = segment.strip_prefix("[GIN]") {
                // `[GIN] 2026/11/29 - 12:00:00`
                let g = gin.trim().replace(" - ", " ");
                let mut parts = g.splitn(2, ' ');
                if let (Some(date), Some(time)) = (parts.next(), parts.next()) {
                    if entry.timestamp.is_none() && date.len() == 10 {
                        entry.timestamp =
                            Some(format!("{} {}", date.replace('/', "-"), time.trim()));
                    }
                    continue;
                }
            }
            if entry.status.is_none()
                && let Some(code) = status_from(segment)
            {
                entry.status = Some(code);
                continue;
            }
            if entry.latency.is_none()
                && !segment.contains(' ')
                && let Some(ms) = parse_duration_ms(segment)
            {
                entry.latency = Some(segment.to_string());
                entry.latency_ms = Some(ms);
                continue;
            }
            if entry.ip.is_none() && (is_ipv4(segment) || is_ipv6(segment)) {
                entry.ip = Some(segment.to_string());
                continue;
            }
            if entry.request_id.is_none() && is_short_request_id(segment) {
                if segment != "--------" {
                    entry.request_id = Some(segment.to_string());
                }
                continue;
            }
            if entry.method.is_none() {
                let first = segment.split_whitespace().next().unwrap_or_default();
                if HTTP_METHODS.contains(&first)
                    && let Some((method, path)) = method_and_path(segment)
                {
                    entry.method = Some(method);
                    entry.path = path;
                    continue;
                }
            }
            message_parts.push(segment);
        }
    } else {
        message_parts.push(rest);
    }
    entry.message = message_parts.join(" | ");

    if entry.method.is_none()
        && let Some((method, path)) = method_and_path(rest)
    {
        entry.method = Some(method);
        entry.path = path;
    }

    for (key, value) in key_values(rest) {
        let v = value.trim();
        if v.is_empty() {
            continue;
        }
        match key.as_str() {
            "model" => entry.model = entry.model.take().or(Some(v.to_string())),
            "client" | "client_id" | "api_key_name" | "client-key" => {
                entry.client = entry.client.take().or(Some(v.to_string()))
            }
            "account" | "auth" | "auth_name" | "credential" => {
                entry.account = entry.account.take().or(Some(v.to_string()))
            }
            "provider" | "channel" => {
                entry.provider = entry.provider.take().or(Some(v.to_string()))
            }
            "input_tokens" | "prompt_tokens" | "input" => {
                entry.input_tokens = entry.input_tokens.or(parse_count(v))
            }
            "output_tokens" | "completion_tokens" | "output" => {
                entry.output_tokens = entry.output_tokens.or(parse_count(v))
            }
            "tokens" | "total_tokens" => entry.total_tokens = entry.total_tokens.or(parse_count(v)),
            "latency" | "duration" | "elapsed" | "took" => {
                if entry.latency.is_none()
                    && let Some(ms) = parse_duration_ms(v)
                {
                    entry.latency = Some(v.to_string());
                    entry.latency_ms = Some(ms);
                }
            }
            "status" | "status_code" | "code" => {
                if entry.status.is_none() {
                    entry.status = status_from(v);
                }
            }
            "request_id" | "request-id" | "requestid"
                if entry.request_id.is_none() && !v.chars().all(|c| c == '-') =>
            {
                entry.request_id = Some(v.to_string());
            }
            _ => {}
        }
    }
    if entry.total_tokens.is_none()
        && let (Some(i), Some(o)) = (entry.input_tokens, entry.output_tokens)
    {
        entry.total_tokens = Some(i + o);
    }
    if entry.level.is_none() {
        entry.level = infer_level(raw);
    }
    entry
}

/// `2xx`..`5xx`.
pub fn status_group(status: Option<u16>) -> Option<&'static str> {
    match status? {
        200..=299 => Some("2xx"),
        300..=399 => Some("3xx"),
        400..=499 => Some("4xx"),
        500..=599 => Some("5xx"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ring_buffer_wraps_at_capacity() {
        let mut ring = LogRingBuffer::new(3);
        assert!(ring.is_empty());
        for i in 0..3 {
            assert_eq!(ring.push(i), None);
        }
        assert!(ring.is_full());
        assert_eq!(ring.push(3), Some(0));
        assert_eq!(ring.push(4), Some(1));
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), vec![2, 3, 4]);
        assert_eq!(
            ring.iter().rev().copied().collect::<Vec<_>>(),
            vec![4, 3, 2]
        );
        assert_eq!(ring.get(0), Some(&2));
        assert_eq!(ring.last(), Some(&4));
        assert_eq!(ring.get(3), None);
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.total_pushed(), 5);
        assert_eq!(ring.evicted(), 2);
        assert_eq!(ring.tail(2).copied().collect::<Vec<_>>(), vec![3, 4]);
        ring.clear();
        assert!(ring.is_empty() && ring.evicted() == 0);
        assert_eq!(LogRingBuffer::<u8>::new(0).capacity(), 1);
    }

    #[test]
    fn ring_buffer_default_capacity_handles_many_pushes() {
        let mut ring = LogRingBuffer::default();
        for i in 0..25_000u32 {
            ring.push(i);
        }
        assert_eq!(ring.len(), DEFAULT_LOG_CAPACITY);
        assert_eq!(ring.get(0), Some(&15_000));
        assert_eq!(ring.last(), Some(&24_999));
    }

    fn page(lines: &[&str], next: Option<&str>, reset: bool) -> LogsResponse {
        LogsResponse {
            lines: lines.iter().map(|s| s.to_string()).collect(),
            latest_after: Some(10),
            next_cursor: next.map(str::to_string),
            cursor_reset: reset,
        }
    }

    #[test]
    fn stream_appends_after_cursor_and_replaces_on_reset() {
        let mut stream = LogStream::with_capacity(100);
        let first = stream.apply_page(&page(&["a", "b"], Some("c1"), false), None);
        assert!(first.replaced && !first.cursor_reset);
        assert_eq!(stream.cursor.as_deref(), Some("c1"));
        assert_eq!(stream.next_query().cursor.as_deref(), Some("c1"));

        let second = stream.apply_page(&page(&["c"], Some("c2"), false), Some("c1"));
        assert!(!second.replaced);
        assert_eq!(stream.buffer.len(), 3);
        let ids: Vec<u64> = stream.buffer.iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![0, 1, 2]);

        // Rotation: the backend resets the cursor; the page replaces the buffer.
        let reset = stream.apply_page(&page(&["x"], Some(""), true), Some("c2"));
        assert!(reset.replaced && reset.cursor_reset);
        assert_eq!(stream.buffer.len(), 1);
        assert_eq!(stream.buffer.get(0).unwrap().raw, "x");
        assert_eq!(stream.cursor, None, "an explicit empty cursor clears it");
        assert_eq!(stream.next_query().cursor, None);
        assert_eq!(stream.buffer.get(0).unwrap().id, 3, "ids stay monotonic");
    }

    #[test]
    fn stream_catch_up_only_for_full_pages() {
        let mut stream = LogStream::with_capacity(10);
        let lines: Vec<String> = (0..LOG_PAGE_SIZE).map(|i| i.to_string()).collect();
        let full = LogsResponse {
            lines,
            latest_after: None,
            next_cursor: Some("n2".into()),
            cursor_reset: false,
        };
        assert!(stream.apply_page(&full, Some("n1")).catch_up);
        assert_eq!(stream.buffer.len(), 10, "ring keeps only its capacity");
        assert!(
            !stream
                .apply_page(&page(&["a"], Some("n3"), false), Some("n2"))
                .catch_up
        );
    }

    #[test]
    fn normalizes_logs_response() {
        let r = normalize_logs_response(&json!({
            "lines": ["a", 1, "b"], "latest-timestamp": "1700000000",
            "next-cursor": "", "cursor-reset": "true"
        }));
        assert_eq!(r.lines, vec!["a", "b"]);
        assert_eq!(r.latest_after, Some(1_700_000_000));
        assert_eq!(r.next_cursor.as_deref(), Some(""));
        assert!(r.cursor_reset);
        assert_eq!(
            normalize_logs_response(&json!(null)),
            LogsResponse::default()
        );
        let files = normalize_error_logs(&json!({"files": [
            {"name": "e1.log", "size": 12, "modified": 1700000000},
            {"name": " "}, {"size": 1}, {"name": "e2.log", "size": -1}
        ]}));
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].size, Some(12));
        assert_eq!(files[1].size, None);
    }

    #[test]
    fn parses_gin_access_line() {
        let line = "[2026-11-29 10:11:12.345] [info] [server.go:88] [GIN] 2026/11/29 - 10:11:12 \
                    | 200 |   1.234567ms |       127.0.0.1 | POST     \"/v1/chat/completions\"";
        let e = parse_log_line(line);
        assert_eq!(e.timestamp.as_deref(), Some("2026-11-29 10:11:12.345"));
        assert_eq!(e.level, Some(LogLevel::Info));
        assert_eq!(e.source.as_deref(), Some("server.go:88"));
        assert_eq!(e.status, Some(200));
        assert_eq!(e.latency.as_deref(), Some("1.234567ms"));
        assert!((e.latency_ms.unwrap() - 1.234567).abs() < 1e-9);
        assert_eq!(e.ip.as_deref(), Some("127.0.0.1"));
        assert_eq!(e.method.as_deref(), Some("POST"));
        assert_eq!(e.path.as_deref(), Some("/v1/chat/completions"));
        assert_eq!(status_group(e.status), Some("2xx"));
    }

    #[test]
    fn parses_key_value_usage_line() {
        let line = "2026-11-29T10:11:12 [a1b2c3d4] warn request done model=claude-x client=\"team a\" \
                    account=acct-1 input_tokens=120 output_tokens=30 latency=2.5s status=429";
        let e = parse_log_line(line);
        assert_eq!(e.request_id.as_deref(), Some("a1b2c3d4"));
        assert_eq!(e.level, Some(LogLevel::Warn));
        assert_eq!(e.model.as_deref(), Some("claude-x"));
        assert_eq!(e.client.as_deref(), Some("team a"));
        assert_eq!(e.account.as_deref(), Some("acct-1"));
        assert_eq!(e.total_tokens, Some(150));
        assert_eq!(e.latency_ms, Some(2500.0));
        assert_eq!(e.status, Some(429));
    }

    #[test]
    fn plain_lines_keep_message_and_infer_level() {
        let e = parse_log_line("something failed: error opening file");
        assert_eq!(e.level, Some(LogLevel::Error));
        assert_eq!(e.message, "something failed: error opening file");
        assert_eq!(e.status, None);
        assert_eq!(parse_duration_ms("1m30s"), Some(90_000.0));
        assert_eq!(parse_duration_ms("850µs"), Some(0.85));
        assert_eq!(parse_duration_ms("abc"), None);
        assert_eq!(parse_duration_ms("12"), None);
    }

    #[test]
    fn multibyte_lines_never_panic_in_timestamp_parsing() {
        let lines = [
            "警告: 上游连接失败，正在重试 (attempt 2)",
            "[警告] 上游连接失败，正在重试",
            "2026-1é-01 12:00:00 info almost a timestamp",
            "😀😀😀😀😀😀 emoji line",
            "2026-11-01 12:00:00.éé odd fraction",
            "[2026-11-01T12:00:0é] bad seconds",
        ];
        for line in lines {
            assert!(line.len() >= 19);
            let _ = parse_log_line(line);
        }
        assert_eq!(take_timestamp(lines[0]), None);
        assert_eq!(take_timestamp(lines[2]), None);
        assert_eq!(take_timestamp(lines[5]), None);
        let (ts, rest) = take_timestamp("2026-11-01 12:00:00 警告 上游").unwrap();
        assert_eq!(ts, "2026-11-01 12:00:00");
        assert_eq!(rest, "警告 上游");
        let (ts, _) = take_timestamp(lines[4]).unwrap();
        assert_eq!(ts, "2026-11-01 12:00:00");
    }
}
