//! Traffic: the live request log.
//!
//! A ring buffer of parsed request lines (`TrafficState::entries`), pulled incrementally from
//! `GET /observability/logs` with the backend's cursor, filtered by status, free-text search and
//! an optional Usage cross-filter, and shown as a virtualised stream beside a request inspector.
//! The toolbar also exports the visible rows and lists the backend's error-log files.
//!
//! [`fetch_logs`] is the polling entry point for the shell (it does nothing while paused);
//! the Refresh button always fetches.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{Cx, El, GrowthSpec, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, SegmentedControl, TextInput};
use serde_json::{Value, json};

use crate::api::bundle;
use crate::api::http::{ApiError, now_ms};
use crate::api::logs::{self as logs_api, LOG_PAGE_SIZE, LogsQuery};
use crate::api::types::{ErrorLogFile, LogEntry as ApiLogEntry, LogLevel, LogsResponse};
use crate::state::{AppState, LogEntry, QuotaStatusFilter, Route, StatusFilter, TrafficState, spawn_task};
use crate::theme::{Palette, Theme, Tone, icons, metrics, ty};
use crate::views::{badge, empty_state, fmt_count};

/// Fixed height of one stream row (two text lines plus padding).
const ROW_H: f32 = 44.0;
/// Stream column widths; Model takes the rest.
const COL_TIME: f32 = 72.0;
const COL_STATUS: f32 = 56.0;
const COL_TOKENS: f32 = 72.0;
const COL_LATENCY: f32 = 72.0;
/// Placeholder in the generated cURL; the management key is never put on the clipboard.
const CURL_KEY_PLACEHOLDER: &str = "$CPA_API_KEY";

// =============================================================================================
// Data: fetching, parsing, applying pages
// =============================================================================================

/// Pulls the next log page unless the stream is paused, a pull is already in flight, or there
/// is no live connection. Safe to call from shell polling or connect hooks.
pub fn fetch_logs(s: &mut AppState) {
    if s.traffic.paused {
        return;
    }
    request_logs(s);
}

/// Pulls the next log page regardless of the pause toggle (the Refresh button).
fn request_logs(s: &mut AppState) -> bool {
    if s.traffic.loading || !s.session.connected() {
        return false;
    }
    let Some(handle) = s.handle.clone() else {
        return false;
    };
    let revision = s.session.revision;
    let client = s.session.client.clone();
    let query = next_query(&s.traffic);
    s.traffic.loading = true;
    spawn_task(async move {
        let result = logs_api::fetch_logs(&client, &query).await;
        handle.update_if(move |s: &mut AppState, _tx: &mut Tx| {
            // Logout/connect replaced the traffic state: this answer belongs to nobody.
            if !s.session.is_current(revision) {
                return false;
            }
            s.traffic.loading = false;
            match result {
                Ok(response) => {
                    s.traffic.error = None;
                    let outcome = apply_page(&mut s.traffic, &response, &query);
                    if outcome.reset {
                        s.toast(Tone::Info, "Logs were rotated on the server; the stream restarted");
                    }
                    if outcome.catch_up {
                        request_logs(s);
                    }
                }
                Err(err) if err.is_stale() => {}
                Err(err) => s.traffic.error = Some(describe_error(&err)),
            }
            true
        });
    });
    true
}

fn describe_error(err: &ApiError) -> String {
    if logs_api::is_logging_to_file_disabled(err) {
        "Request logging to file is disabled on the backend. Enable it in Proxy config to see \
         traffic here."
            .to_owned()
    } else {
        format!("Could not load logs: {err}")
    }
}

/// The opaque cursor when the backend gave one, else `after` the latest timestamp seen.
fn next_query(tr: &TrafficState) -> LogsQuery {
    let cursor = tr.next_cursor.clone().filter(|c| !c.is_empty());
    LogsQuery {
        after: if cursor.is_none() { tr.cursor } else { None },
        cursor,
        limit: Some(LOG_PAGE_SIZE),
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PageOutcome {
    appended: usize,
    reset: bool,
    catch_up: bool,
}

/// Applies one page fetched with `query`: incremental pages append, a first page or a backend
/// `cursor-reset` replaces the buffer. Ids stay monotonic across replacements so a stale
/// selection never lands on a different request.
fn apply_page(tr: &mut TrafficState, response: &LogsResponse, query: &LogsQuery) -> PageOutcome {
    let incremental = query.cursor.is_some() || query.after.is_some();
    let replace = !incremental || response.cursor_reset;
    let mut next_id = tr.entries.last().map_or(1, |e| e.id + 1);
    if replace {
        tr.entries.clear();
        tr.selected = None;
    }
    let mut appended = 0;
    let mut last_ts = 0;
    for line in &response.lines {
        let parsed = logs_api::parse_log_line(line);
        if let Some(mut entry) = to_traffic_entry(&parsed, last_ts) {
            entry.id = next_id;
            next_id += 1;
            last_ts = entry.ts_ms;
            tr.entries.push(entry);
            appended += 1;
        }
    }
    // Drop a selection that fell out of the ring.
    if tr.selected.is_some() && tr.selected_entry().is_none() {
        tr.selected = None;
    }

    // `Some("")` explicitly clears the cursor after a reset.
    if let Some(next) = &response.next_cursor {
        tr.next_cursor = Some(next.clone()).filter(|c| !c.is_empty());
    } else if replace {
        tr.next_cursor = None;
    }
    if let Some(latest) = response.latest_after {
        tr.cursor = Some(latest);
    }
    tr.rate_per_min = rate_per_min(tr);

    let catch_up = match (query.cursor.as_deref(), response.next_cursor.as_deref()) {
        (Some(req), Some(next)) => {
            !next.is_empty()
                && next != req
                && !response.cursor_reset
                && response.lines.len() >= LOG_PAGE_SIZE as usize
        }
        _ => false,
    };
    PageOutcome { appended, reset: response.cursor_reset, catch_up }
}

/// Requests within the minute before the newest entry (log clocks may not match ours).
fn rate_per_min(tr: &TrafficState) -> f32 {
    let Some(newest) = tr.entries.last().map(|e| e.ts_ms).filter(|t| *t > 0) else {
        return 0.0;
    };
    tr.entries.newest().take_while(|e| e.ts_ms >= newest - 60_000).count() as f32
}

/// Maps a parsed log line to a stream row. Lines that are neither requests (status or path) nor
/// errors are application chatter and stay out of the request stream.
fn to_traffic_entry(p: &ApiLogEntry, fallback_ts: i64) -> Option<LogEntry> {
    let is_error_level = matches!(p.level, Some(LogLevel::Error | LogLevel::Fatal));
    if p.status.is_none() && p.path.is_none() && !is_error_level {
        return None;
    }
    let status = p.status.unwrap_or(0);
    let message = p.message.trim();
    let error = (is_error_level || status >= 400)
        .then(|| {
            if message.is_empty() {
                (status > 0).then(|| format!("HTTP {status}"))
            } else {
                Some(message.to_owned())
            }
        })
        .flatten();
    let tokens_in = p.input_tokens.unwrap_or(0);
    let tokens_out = p
        .output_tokens
        .or_else(|| p.total_tokens.map(|t| t.saturating_sub(tokens_in)))
        .unwrap_or(0);
    Some(LogEntry {
        id: 0,
        ts_ms: p.timestamp.as_deref().and_then(parse_timestamp_ms).unwrap_or(fallback_ts),
        method: p.method.clone().unwrap_or_default(),
        path: p.path.clone().unwrap_or_default(),
        status,
        model: p.model.clone().unwrap_or_default(),
        provider: p.provider.clone().unwrap_or_default(),
        client: p.client.clone().unwrap_or_default(),
        account: p.account.clone().unwrap_or_default(),
        latency_ms: p.latency_ms.map_or(0, |ms| ms.round().clamp(0.0, u32::MAX as f64) as u32),
        tokens_in,
        tokens_out,
        error,
        raw: p.raw.clone(),
    })
}

/// `2026-11-29 12:34:56(.789)` / `2026-11-29T12:34:56` as naive Unix milliseconds. The log's
/// wall clock is kept as written: [`fmt_clock`] formats it back with the same arithmetic.
fn parse_timestamp_ms(ts: &str) -> Option<i64> {
    let b = ts.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| ts.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let frac = if b.get(19) == Some(&b'.') {
        let digits: String = ts[20..].chars().take(3).take_while(char::is_ascii_digit).collect();
        match digits.len() {
            0 => 0,
            n => digits.parse::<i64>().ok()? * 10_i64.pow(3 - n as u32),
        }
    } else {
        0
    };
    Some(((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60_000 + s * 1000 + frac)
}

/// Howard Hinnant's days-from-civil (proleptic Gregorian, 1970-01-01 = 0).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `HH:MM:SS`.
fn fmt_clock(ms: i64) -> String {
    if ms <= 0 {
        return "--:--:--".to_owned();
    }
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// `2026-11-29 12:34:56.789`.
fn fmt_datetime(ms: i64) -> String {
    if ms <= 0 {
        return "—".to_owned();
    }
    let (y, m, d) = civil_from_days(ms.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02} {}.{:03}", fmt_clock(ms), ms.rem_euclid(1000))
}

/// Unix seconds as `2026-11-29 12:34` (UTC).
fn fmt_unix_minutes(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", s / 3600, s / 60 % 60)
}

fn fmt_bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn fmt_latency(ms: u32) -> String {
    match ms {
        0 => "—".to_owned(),
        1..=9_999 => format!("{ms} ms"),
        _ => format!("{:.1} s", ms as f64 / 1000.0),
    }
}

fn status_tone(status: u16) -> Tone {
    if status == 0 { Tone::Err } else { Palette::http_tone(status) }
}

fn status_label(status: u16) -> String {
    if status == 0 { "ERR".to_owned() } else { status.to_string() }
}

/// The raw line, pretty-printed when it carries a JSON object.
fn pretty_payload(raw: &str) -> String {
    let trimmed = raw.trim();
    let candidate = match (trimmed.find('{'), trimmed.rfind('}')) {
        (Some(a), Some(b)) if b > a => &trimmed[a..=b],
        _ => return trimmed.to_owned(),
    };
    match serde_json::from_str::<Value>(candidate) {
        Ok(v @ Value::Object(_)) => {
            let pretty = serde_json::to_string_pretty(&v).unwrap_or_else(|_| candidate.to_owned());
            let prefix = trimmed[..trimmed.len() - trimmed[trimmed.find('{').unwrap_or(0)..].len()].trim();
            if prefix.is_empty() { pretty } else { format!("{prefix}\n{pretty}") }
        }
        _ => trimmed.to_owned(),
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A reproducible cURL for the request, with a key placeholder instead of any secret.
fn curl_for(base_url: &str, e: &LogEntry) -> String {
    let base = if base_url.trim().is_empty() { "http://localhost:8317" } else { base_url.trim_end_matches('/') };
    let method = if e.method.is_empty() { "POST" } else { e.method.as_str() };
    let path = if e.path.is_empty() { "/v1/chat/completions" } else { e.path.as_str() };
    let mut out = format!(
        "curl -X {method} {} \\\n  -H {} \\\n  -H 'Content-Type: application/json'",
        shell_quote(&format!("{base}{path}")),
        shell_quote(&format!("Authorization: Bearer {CURL_KEY_PLACEHOLDER}")).replace('\'', "\""),
    );
    if !matches!(method, "GET" | "HEAD" | "DELETE") {
        let body = if e.model.is_empty() {
            json!({ "messages": [] })
        } else {
            json!({ "model": e.model, "messages": [] })
        };
        out.push_str(&format!(" \\\n  -d {}", shell_quote(&body.to_string())));
    }
    out
}

fn export_json(entries: &[&LogEntry]) -> String {
    let rows: Vec<Value> = entries
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "timestamp": fmt_datetime(e.ts_ms),
                "method": e.method,
                "path": e.path,
                "status": e.status,
                "model": e.model,
                "provider": e.provider,
                "client": e.client,
                "account": e.account,
                "latency_ms": e.latency_ms,
                "input_tokens": e.tokens_in,
                "output_tokens": e.tokens_out,
                "error": e.error,
                "raw": e.raw,
            })
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(rows)).unwrap_or_else(|_| "[]".to_owned())
}

/// Reduces a (server-supplied) file name to its last path component so a native save can never
/// escape the temp directory (`../../etc/passwd` → `passwd`, `/abs/path` → `path`). Empty, `.`
/// and `..` names fall back to `error.log`.
fn safe_filename(filename: &str) -> &str {
    std::path::Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("error.log")
}

/// Hands a file to the user: a browser download on the web, a temp-dir file natively.
fn deliver_file(s: &mut AppState, filename: &str, mime: &str, content: &str) {
    let filename = safe_filename(filename);
    #[cfg(target_arch = "wasm32")]
    {
        match bundle::trigger_browser_download(filename, mime, content) {
            Ok(()) => s.toast(Tone::Ok, format!("Downloaded {filename}")),
            Err(err) => s.toast(Tone::Err, format!("Download failed: {err}")),
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mime;
        let path = std::env::temp_dir().join(filename);
        match bundle::save_export(&path, content) {
            Ok(()) => s.toast(Tone::Ok, format!("Saved {}", path.display())),
            Err(err) => s.toast(Tone::Err, format!("Save failed: {err}")),
        }
    }
}

// =============================================================================================
// Handlers
// =============================================================================================

fn export_visible(s: &mut AppState) {
    let visible: Vec<&LogEntry> = s.traffic.visible().collect();
    if visible.is_empty() {
        s.toast(Tone::Warn, "Nothing to export: no requests match the current filters");
        return;
    }
    let count = visible.len();
    let content = export_json(&visible);
    let filename = bundle::export_filename("traffic", "json", now_ms());
    deliver_file(s, &filename, "application/json", &content);
    s.toast(Tone::Info, format!("Exported {} request{}", fmt_count(count as u64), plural(count)));
}

fn toggle_error_files(s: &mut AppState) {
    s.traffic.error_files_open ^= true;
    if s.traffic.error_files_open {
        load_error_files(s);
    }
}

fn load_error_files(s: &mut AppState) {
    if !s.session.connected() {
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let revision = s.session.revision;
    let client = s.session.client.clone();
    spawn_task(async move {
        let result = logs_api::fetch_error_logs(&client).await;
        handle.update_if(move |s: &mut AppState, _tx: &mut Tx| {
            if !s.session.is_current(revision) {
                return false;
            }
            match result {
                Ok(mut files) => {
                    files.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
                    s.traffic.error_files = files;
                }
                Err(err) if err.is_stale() => return false,
                Err(err) => s.toast(Tone::Err, describe_error(&err)),
            }
            true
        });
    });
}

fn download_error_file(s: &mut AppState, name: String) {
    if !s.session.connected() {
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let revision = s.session.revision;
    let client = s.session.client.clone();
    spawn_task(async move {
        let result = logs_api::download_error_log(&client, &name).await;
        handle.update_if(move |s: &mut AppState, _tx: &mut Tx| {
            if !s.session.is_current(revision) {
                return false;
            }
            match result {
                Ok(body) => deliver_file(s, &name, "text/plain", &body),
                Err(err) if err.is_stale() => return false,
                Err(err) => s.toast(Tone::Err, format!("Could not download {name}: {err}")),
            }
            true
        });
    });
}

fn open_quota_for(s: &mut AppState, id: u64) {
    let Some(e) = s.traffic.entries.iter().find(|e| e.id == id) else {
        return;
    };
    let term = if e.account.is_empty() { e.provider.clone() } else { e.account.clone() };
    s.quotas.search = TextEdit::new(term);
    s.quotas.status_filter = QuotaStatusFilter::All;
    s.quotas.provider_tab = "all".to_owned();
    s.navigate(Route::Quotas);
    // Quotas may never have been opened: make sure it loads.
    crate::shell::ensure_route_loaded(s);
}

fn copy_curl(s: &mut AppState, tx: &mut Tx, id: u64) {
    let Some(e) = s.traffic.entries.iter().find(|e| e.id == id) else {
        return;
    };
    let curl = curl_for(&s.session.base_url, e);
    tx.copy(curl);
    s.toast(Tone::Ok, format!("Copied cURL — replace {CURL_KEY_PLACEHOLDER} with a proxy key"));
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

// =============================================================================================
// View
// =============================================================================================

pub fn view(s: &AppState, _cx: &mut Cx<AppState>, t: &Theme, _layer: &mut Vec<El>) -> El {
    let tr = &s.traffic;
    // One filtered pass per view; rows read their entry back by position (see `stream`).
    let visible: Vec<(usize, u64)> = {
        let len = tr.entries.len();
        let needle_owned = tr.search.text.trim().to_lowercase();
        let needle = needle_owned.as_str();
        tr.entries
            .newest()
            .enumerate()
            .filter(|(_, e)| {
                tr.status_filter.matches(e.status)
                    && tr.cross_filter.as_ref().is_none_or(|f| f.matches(e))
                    && (needle.is_empty()
                        || e.path.to_lowercase().contains(needle)
                        || e.model.to_lowercase().contains(needle)
                        || e.provider.to_lowercase().contains(needle)
                        || e.client.to_lowercase().contains(needle))
            })
            .map(|(rev, e)| (len - 1 - rev, e.id))
            .collect()
    };

    let mut content = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(metrics::PAGE_PAD)
        .pb(metrics::PAGE_PAD)
        .gap(metrics::GAP)
        .child(filter_bar(s, t, visible.len()));
    if let Some(cf) = &tr.cross_filter {
        content = content.child(cross_filter_bar(t, cf.dimension.label(), &cf.value, visible.len(), tr));
    }
    if let Some(err) = &tr.error {
        content = content.child(error_banner(t, err));
    }
    if tr.error_files_open {
        content = content.child(error_files_panel(t, &tr.error_files));
    }
    content = content.child(
        row()
            .key("traffic-split")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(metrics::GAP)
            .items_start()
            .child(stream(s, t, visible))
            .child(inspector(s, t)),
    );

    col()
        .key("traffic")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header(s, t))
        .child(content)
}

fn header(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let tr = &s.traffic;
    let title = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(
            text(Route::Traffic.title())
                .font(ty::PAGE_TITLE)
                .color(p.text)
                .role("heading")
                .level(1),
        )
        .child(text(Route::Traffic.subtitle()).font(ty::SMALL).color(p.text_muted).truncate());

    let refresh = Button::new(if tr.loading { "Refreshing…" } else { "Refresh" })
        .icon(&icons::REFRESH)
        .variant(if tr.loading { ButtonVariant::Loading } else { ButtonVariant::Neutral })
        .disabled(tr.loading || !s.session.connected())
        .help("Fetch new requests now")
        .on_press(|s: &mut AppState| {
            request_logs(s);
        })
        .build(&t.k)
        .key("traffic-refresh");
    let export = Button::new("Export")
        .icon(&icons::DOWNLOAD)
        .variant(ButtonVariant::Neutral)
        .help("Download the requests matching the current filters as JSON")
        .on_press(export_visible)
        .build(&t.k)
        .key("traffic-export");
    let error_files = Button::new("Error files")
        .variant(if tr.error_files_open { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .expanded(tr.error_files_open)
        .help("Show the backend's error log files")
        .on_press(toggle_error_files)
        .build(&t.k)
        .key("traffic-error-files");

    row()
        .key("page-header")
        .w_full()
        .px(metrics::PAGE_PAD)
        .pt(20.0)
        .pb(16.0)
        .gap(8.0)
        .center_y()
        .child(title)
        .child(live_toggle(t, tr.paused))
        .child(refresh)
        .child(export)
        .child(error_files)
}

/// The Live / Paused pill: a pulsing-green dot while streaming, amber when paused.
fn live_toggle(t: &Theme, paused: bool) -> El {
    let p = &t.p;
    let (tone, label, help) = if paused {
        (p.warn, "Paused", "Resume the live stream")
    } else {
        (p.ok, "Live", "Pause the live stream (new requests are held back)")
    };
    row()
        .key("traffic-live")
        .role("button")
        .label(if paused { "Resume live stream" } else { "Pause live stream" })
        .help(help)
        .focusable(true)
        .h(30.0)
        .px(12.0)
        .gap(7.0)
        .center_y()
        .radius(metrics::CONTROL_RADIUS)
        .fill(tone.bg)
        .border(metrics::BORDER, tone.border)
        .hover(p.hover)
        .press(p.press)
        .press_scale(0.97)
        .child(el().size(7.0, 7.0).radius(3.5).fill(tone.fg).a11y_hidden())
        .child(text(label).font(ty::LABEL).color(tone.fg).nowrap())
        .on_press(|s: &mut AppState| {
            s.traffic.paused ^= true;
            if !s.traffic.paused {
                fetch_logs(s);
            }
        })
}

fn filter_bar(s: &AppState, t: &Theme, visible: usize) -> El {
    let p = &t.p;
    let tr = &s.traffic;
    let filters = StatusFilter::ALL.map(StatusFilter::label);
    let count = if visible == tr.entries.len() {
        format!("{} request{}", fmt_count(visible as u64), plural(visible))
    } else {
        format!("{} of {} buffered", group_digits(visible), group_digits(tr.entries.len()))
    };
    row()
        .key("traffic-filters")
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            SegmentedControl::new(&filters, Some(tr.status_filter.index()))
                .fit()
                .label("Status")
                .on_pick(|s: &mut AppState, i: usize, _: &mut Tx| {
                    s.traffic.status_filter = StatusFilter::ALL[i.min(StatusFilter::ALL.len() - 1)];
                })
                .build(&t.k)
                .key("traffic-status"),
        )
        .child(
            TextInput::new(&tr.search)
                .label("Search requests")
                .placeholder("Search path, model, provider, client…")
                .leading_icon(&icons::SEARCH)
                .width(Some(300.0))
                .on_edit(|s: &mut AppState| &mut s.traffic.search)
                .build(&t.k)
                .key("traffic-search"),
        )
        .child(spacer())
        .child(text(count).font(ty::NUM).color(p.text_muted).nowrap())
}

fn group_digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn cross_filter_bar(t: &Theme, dimension: &str, value: &str, visible: usize, tr: &TrafficState) -> El {
    let p = &t.p;
    let info = p.info;
    let chip = row()
        .key("traffic-cross-filter-chip")
        .h(26.0)
        .pl(10.0)
        .pr(4.0)
        .gap(6.0)
        .center_y()
        .radius(13.0)
        .fill(info.bg)
        .border(metrics::BORDER, info.border)
        .child(text(format!("Filtered by {dimension}:")).font(ty::LABEL).color(p.text_muted).nowrap())
        .child(text(value.to_owned()).font(ty::BODY_MEDIUM).color(info.fg).max_w(320.0).truncate())
        .child(
            el().key("clear-cross-filter")
                .role("button")
                .label(format!("Remove {dimension} filter"))
                .focusable(true)
                .size(18.0, 18.0)
                .center()
                .radius(9.0)
                .hover(p.hover)
                .press(p.press)
                .child(icon(&icons::CLOSE, 12.0).color(info.fg))
                .on_press(|s: &mut AppState| s.traffic.cross_filter = None),
        );
    row()
        .key("traffic-cross-filter")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(chip)
        .child(
            text(format!("{} of {} buffered", group_digits(visible), group_digits(tr.entries.len())))
                .font(ty::SMALL)
                .color(p.text_faint)
                .nowrap(),
        )
}

fn error_banner(t: &Theme, message: &str) -> El {
    let err = t.p.err;
    row()
        .key("traffic-error")
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .center_y()
        .radius(metrics::CONTROL_RADIUS)
        .fill(err.bg)
        .border(metrics::BORDER, err.border)
        .role("alert")
        .child(el().size(6.0, 6.0).radius(3.0).fill(err.fg).a11y_hidden())
        .child(text(message.to_owned()).font(ty::SMALL).color(err.fg).wrap().grow(1.0).min_w(0.0))
}

fn error_files_panel(t: &Theme, files: &[ErrorLogFile]) -> El {
    let p = &t.p;
    let mut list = col().key("traffic-error-file-list").w_full().max_h(220.0).min_h(0.0);
    if files.is_empty() {
        list = list.child(
            text("No error log files on the server.")
                .font(ty::SMALL)
                .color(p.text_faint)
                .py(6.0),
        );
    } else {
        for (i, f) in files.iter().enumerate() {
            let meta = match (f.size, f.modified) {
                (Some(size), Some(m)) => format!("{} · {}", fmt_bytes(size), fmt_unix_minutes(m)),
                (Some(size), None) => fmt_bytes(size),
                (None, Some(m)) => fmt_unix_minutes(m),
                (None, None) => String::new(),
            };
            let name = f.name.clone();
            let mut r = row()
                .key(format!("traffic-error-file-{i}"))
                .w_full()
                .py(6.0)
                .gap(10.0)
                .center_y()
                .child(text(f.name.clone()).font(ty::MONO).color(p.text).grow(1.0).min_w(0.0).truncate_middle())
                .child(text(meta).font(ty::NUM).color(p.text_muted).nowrap())
                .child(
                    Button::new("Download")
                        .icon(&icons::DOWNLOAD)
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppState| download_error_file(s, name.clone()))
                        .build(&t.k)
                        .key(format!("traffic-error-file-dl-{i}")),
                );
            if i > 0 {
                r = r.border_sides([metrics::BORDER, 0.0, 0.0, 0.0], p.divider);
            }
            list = list.child(r);
        }
    }
    col()
        .key("traffic-error-files-panel")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("Error log files").font(ty::TITLE).color(p.text))
                .child(badge(t, files.len().to_string(), Tone::Neutral))
                .child(spacer())
                .child(
                    Button::new("Reload")
                        .icon(&icons::REFRESH)
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(load_error_files)
                        .build(&t.k)
                        .key("traffic-error-files-reload"),
                )
                .child(
                    Button::new("Close")
                        .icon(&icons::CLOSE)
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(|s: &mut AppState| s.traffic.error_files_open = false)
                        .build(&t.k)
                        .key("traffic-error-files-close"),
                ),
        )
        .child(
            col()
                .key("traffic-error-files-scroll")
                .w_full()
                .max_h(220.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
}

fn pane(t: &Theme, key: &str) -> El {
    col()
        .key(key.to_owned())
        .h_full()
        .min_h(0.0)
        .radius(metrics::CARD_RADIUS)
        .fill(t.p.surface)
        .border(metrics::BORDER, t.p.border)
        .clip_soft(0.0)
}

fn column_label(t: &Theme, label: &str, width: Option<f32>, right: bool) -> El {
    let mut cell = row().center_y();
    cell = match width {
        Some(w) => cell.w(w),
        None => cell.grow(1.0).min_w(0.0),
    };
    if right {
        cell = cell.justify_end();
    }
    cell.child(text(label.to_owned()).font(ty::CAPTION).color(t.p.text_faint).nowrap())
}

/// The virtualised request stream. Rows are keyed by entry id, built on demand from the ring
/// position captured here (re-checked against the id in case the ring moved since).
fn stream(s: &AppState, t: &Theme, visible: Vec<(usize, u64)>) -> El {
    let p = &t.p;
    let tr = &s.traffic;
    let header = row()
        .key("traffic-stream-head")
        .w_full()
        .h(32.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, metrics::BORDER, 0.0], p.divider)
        .child(column_label(t, "Time", Some(COL_TIME), false))
        .child(column_label(t, "Status", Some(COL_STATUS), false))
        .child(column_label(t, "Model", None, false))
        .child(column_label(t, "Tokens", Some(COL_TOKENS), true))
        .child(column_label(t, "Latency", Some(COL_LATENCY), true));

    let body = if visible.is_empty() {
        let (title, msg) = if tr.entries.is_empty() {
            if tr.loading {
                ("Loading requests…", "Fetching the latest log page from the backend.")
            } else if tr.paused {
                ("Stream paused", "Press Live to resume pulling requests.")
            } else {
                ("Waiting for requests", "Requests routed through the proxy appear here as they happen.")
            }
        } else {
            ("No matching requests", "Nothing in the buffer matches the status filter, search or cross-filter.")
        };
        col()
            .key("traffic-stream-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(16.0)
            .child(empty_state(t, title, msg))
    } else {
        let version = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for (_, id) in &visible {
                id.hash(&mut h);
            }
            h.finish()
        };
        let count = visible.len();
        let rows_data: Rc<Vec<(usize, u64)>> = Rc::new(visible);
        let keys = Rc::clone(&rows_data);
        let theme = t.clone();
        let rows = col()
            .key("traffic-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                ROW_H,
                move |_: &AppState, i| {
                    Cow::Owned(keys.get(i).map_or_else(|| format!("traffic-row-x{i}"), |(_, id)| format!("traffic-row-{id}")))
                },
                move |s: &AppState, i| {
                    let Some(&(pos, id)) = rows_data.get(i) else {
                        return el().w_full().h(ROW_H);
                    };
                    let entry = s
                        .traffic
                        .entries
                        .iter()
                        .nth(pos)
                        .filter(|e| e.id == id)
                        .or_else(|| s.traffic.entries.iter().find(|e| e.id == id));
                    let prev = i.checked_sub(1).and_then(|j| rows_data.get(j)).map(|r| r.1);
                    let next = rows_data.get(i + 1).map(|r| r.1);
                    match entry {
                        Some(e) => stream_row(&theme, e, s.traffic.selected == Some(e.id), prev, next),
                        None => el().w_full().h(ROW_H),
                    }
                },
            )
            .virtual_rows_version(version);
        col()
            .key("traffic-stream-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(12.0)
            .child(rows)
    };

    pane(t, "traffic-stream")
        .w_frac(0.58)
        .min_w(420.0)
        .shrink()
        .role("listbox")
        .label("Request stream")
        .child(header)
        .child(body)
}

fn stream_row(t: &Theme, e: &LogEntry, selected: bool, prev: Option<u64>, next: Option<u64>) -> El {
    let p = &t.p;
    let id = e.id;
    let tone = status_tone(e.status);
    let model = if e.model.is_empty() {
        if e.path.is_empty() { "—".to_owned() } else { e.path.clone() }
    } else {
        e.model.clone()
    };
    let subtitle = [e.client.as_str(), e.provider.as_str()]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let subtitle = if subtitle.is_empty() { format!("{} {}", e.method, e.path).trim().to_owned() } else { subtitle };
    let tokens = e.tokens_in + e.tokens_out;

    let mut r = row()
        .w_full()
        .h(ROW_H)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .role("option")
        .label(format!("{} {} {}", status_label(e.status), model, fmt_clock(e.ts_ms)))
        .focusable(true)
        .border_sides([0.0, 0.0, metrics::BORDER, 0.0], p.divider)
        .hover(p.hover)
        .press(p.press)
        .child(text(fmt_clock(e.ts_ms)).font(ty::MONO_SMALL).color(p.text_muted).w(COL_TIME).nowrap())
        .child(row().w(COL_STATUS).center_y().child(badge(t, status_label(e.status), tone)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(model).font(ty::BODY_MEDIUM).color(p.text).truncate())
                .child(text(subtitle).font(ty::SMALL).color(p.text_faint).truncate()),
        )
        .child(
            row().w(COL_TOKENS).justify_end().child(
                text(if tokens == 0 { "—".to_owned() } else { fmt_count(tokens) })
                    .font(ty::NUM)
                    .color(p.text_muted)
                    .nowrap(),
            ),
        )
        .child(
            row()
                .w(COL_LATENCY)
                .justify_end()
                .child(text(fmt_latency(e.latency_ms)).font(ty::NUM).color(p.text_muted).nowrap()),
        )
        .on_press(move |s: &mut AppState| s.traffic.selected = Some(id))
        .on_key(move |s: &mut AppState, ev: &rune::KeyEvent, tx: &mut Tx| {
            let target = match ev.key {
                Key::Up => prev,
                Key::Down => next,
                Key::Escape => {
                    s.traffic.selected = None;
                    return true;
                }
                _ => return false,
            };
            if let Some(target) = target {
                s.traffic.selected = Some(target);
                let key = format!("traffic-row-{target}");
                tx.scroll_into_view(&key);
                tx.focus(&key, true);
            }
            true
        });
    if selected {
        r = r
            .fill(p.accent_soft)
            .box_shadow(rune::Shadow { inset: true, x: 2.0, y: 0.0, blur: 0.0, spread: 0.0, color: p.accent })
            .focus_selected(true);
    }
    r
}

fn kv(t: &Theme, label: &str, value: String, value_color: rune::Color, mono: bool) -> El {
    let p = &t.p;
    row()
        .w_full()
        .py(5.0)
        .gap(12.0)
        .items_start()
        .child(text(label.to_owned()).font(ty::CAPTION).color(p.text_faint).w(116.0).nowrap())
        .child(
            text(value)
                .font(if mono { ty::MONO_SMALL } else { ty::BODY })
                .color(value_color)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

fn or_dash(v: &str) -> String {
    if v.is_empty() { "—".to_owned() } else { v.to_owned() }
}

fn inspector(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let base = pane(t, "traffic-inspector").grow(1.0).min_w(320.0).label("Request inspector");
    let Some(e) = s.traffic.selected_entry() else {
        return base.child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(16.0)
                .center()
                .child(empty_state(
                    t,
                    "No request selected",
                    "Pick a row in the stream to inspect its route, tokens, latency and raw log line.",
                )),
        );
    };
    let id = e.id;
    let tone = status_tone(e.status);
    let method = if e.method.is_empty() { "—" } else { e.method.as_str() };

    let title = row()
        .key("traffic-inspector-head")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(badge(t, status_label(e.status), tone))
        .child(text(method.to_owned()).font(ty::MONO).color(p.text_muted).nowrap())
        .child(text(or_dash(&e.path)).font(ty::MONO).color(p.text).grow(1.0).min_w(0.0).truncate_middle())
        .child(
            el().key("traffic-inspector-close")
                .role("button")
                .label("Close inspector")
                .focusable(true)
                .size(24.0, 24.0)
                .center()
                .radius(6.0)
                .hover(p.hover)
                .press(p.press)
                .child(icon(&icons::CLOSE, 14.0).color(p.text_muted))
                .on_press(|s: &mut AppState| s.traffic.selected = None),
        );

    let tokens = if e.tokens_in == 0 && e.tokens_out == 0 {
        "—".to_owned()
    } else {
        format!(
            "{} in / {} out ({} total)",
            group_digits(e.tokens_in as usize),
            group_digits(e.tokens_out as usize),
            fmt_count(e.tokens_in + e.tokens_out)
        )
    };
    let mut meta = col()
        .key("traffic-inspector-meta")
        .w_full()
        .px(12.0)
        .py(6.0)
        .radius(metrics::CONTROL_RADIUS)
        .fill(p.raised)
        .border(metrics::BORDER, p.border)
        .child(kv(t, "Timestamp", fmt_datetime(e.ts_ms), p.text, true))
        .child(kv(t, "Client", or_dash(&e.client), p.text, false))
        .child(kv(t, "Provider", or_dash(&e.provider), p.text, false))
        .child(kv(t, "Upstream account", or_dash(&e.account), p.text, false))
        .child(kv(t, "Model", or_dash(&e.model), p.text, true))
        .child(kv(t, "Tokens", tokens, p.text, false))
        .child(kv(t, "Latency", fmt_latency(e.latency_ms), p.text, false));
    if let Some(err) = &e.error {
        meta = meta.child(
            row()
                .key("traffic-inspector-error")
                .w_full()
                .mt(4.0)
                .padding(8.0)
                .gap(12.0)
                .items_start()
                .radius(6.0)
                .fill(p.err.bg)
                .border(metrics::BORDER, p.err.border)
                .child(text("Error").font(ty::CAPTION).color(p.err.fg).w(108.0).nowrap())
                .child(text(err.clone()).font(ty::MONO_SMALL).color(p.err.fg).grow(1.0).min_w(0.0).wrap()),
        );
    }

    let raw = col()
        .key("traffic-inspector-raw")
        .w_full()
        .grow(1.0)
        .min_h(120.0)
        .radius(metrics::CONTROL_RADIUS)
        .fill(p.page)
        .border(metrics::BORDER, p.border)
        .scroll_xy()
        .child(
            text(pretty_payload(&e.raw))
                .font(ty::MONO_SMALL)
                .color(p.text_muted)
                .selectable(true)
                .wrap()
                .w_full()
                .min_w(0.0)
                .padding(12.0),
        );

    let has_target = !e.account.is_empty() || !e.provider.is_empty();
    let actions = row()
        .key("traffic-inspector-actions")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            Button::new("Copy cURL")
                .variant(ButtonVariant::Neutral)
                .help("Copy a cURL that replays this route (with a key placeholder)")
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| copy_curl(s, tx, id))
                .build(&t.k)
                .key("traffic-copy-curl"),
        )
        .child(
            Button::new("Open quota")
                .icon(&icons::QUOTAS)
                .variant(ButtonVariant::Outline)
                .disabled(!has_target)
                .help("Show this account's quota")
                .on_press(move |s: &mut AppState| open_quota_for(s, id))
                .build(&t.k)
                .key("traffic-open-quota"),
        );

    base.child(
        col()
            .key("traffic-inspector-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(16.0)
            .gap(12.0)
            .child(title)
            .child(meta)
            .child(text("Raw log line").font(ty::CAPTION).color(p.text_faint))
            .child(raw)
            .child(actions),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn traffic_error_log_names_cannot_traverse_paths() {
        use super::safe_filename;
        assert_eq!(safe_filename("../../etc/passwd"), "passwd");
        assert_eq!(safe_filename("/abs/path"), "path");
        assert_eq!(safe_filename("error-2026-11-29.log"), "error-2026-11-29.log");
        assert_eq!(safe_filename(".."), "error.log");
        assert_eq!(safe_filename(""), "error.log");
        assert_eq!(safe_filename("/"), "error.log");
        let joined = std::env::temp_dir().join(safe_filename("../../etc/passwd"));
        assert_eq!(joined.parent(), Some(std::env::temp_dir().as_path()));
    }

    use super::*;

    fn response(lines: &[&str], next: Option<&str>, reset: bool) -> LogsResponse {
        LogsResponse {
            lines: lines.iter().map(|l| (*l).to_owned()).collect(),
            latest_after: Some(1_700_000_000),
            next_cursor: next.map(str::to_owned),
            cursor_reset: reset,
        }
    }

    const LINE_OK: &str = "[2026-11-29 12:34:56.789] [info] [GIN] | 200 | 1.5s | 127.0.0.1 | POST \"/v1/chat/completions\" model=claude-sonnet client=claude-code-cli provider=claude account=a@b.c input_tokens=120 output_tokens=30";
    const LINE_429: &str = "[2026-11-29 12:35:00] [warn] [GIN] | 429 | 12ms | 127.0.0.1 | POST \"/v1/messages\" model=gpt-5 client=cli";

    #[test]
    fn timestamps_round_trip() {
        let ms = parse_timestamp_ms("2026-11-29 12:34:56.789").unwrap();
        assert_eq!(fmt_clock(ms), "12:34:56");
        assert_eq!(fmt_datetime(ms), "2026-11-29 12:34:56.789");
        assert_eq!(parse_timestamp_ms("1970-01-01T00:00:01").unwrap(), 1000);
        assert!(parse_timestamp_ms("not a date").is_none());
    }

    #[test]
    fn first_page_replaces_and_cursor_pages_append() {
        let mut tr = TrafficState::default();
        let q = next_query(&tr);
        assert!(q.cursor.is_none() && q.after.is_none());
        let out = apply_page(&mut tr, &response(&[LINE_OK, "plain chatter"], Some("c1"), false), &q);
        assert_eq!(out.appended, 1, "non-request chatter is skipped");
        assert_eq!(tr.next_cursor.as_deref(), Some("c1"));

        let q = next_query(&tr);
        assert_eq!(q.cursor.as_deref(), Some("c1"));
        apply_page(&mut tr, &response(&[LINE_429], Some("c2"), false), &q);
        assert_eq!(tr.entries.len(), 2);
        let ids: Vec<u64> = tr.entries.iter().map(|e| e.id).collect();
        assert!(ids[0] < ids[1], "ids are monotonic");

        let newest = tr.entries.last().unwrap();
        assert_eq!(newest.status, 429);
        assert_eq!(newest.model, "gpt-5");
    }

    #[test]
    fn cursor_reset_replaces_but_keeps_ids_monotonic() {
        let mut tr = TrafficState::default();
        let q = next_query(&tr);
        apply_page(&mut tr, &response(&[LINE_OK], Some("c1"), false), &q);
        let first_id = tr.entries.last().unwrap().id;
        tr.selected = Some(first_id);
        let q = next_query(&tr);
        let out = apply_page(&mut tr, &response(&[LINE_429], Some(""), true), &q);
        assert!(out.reset);
        assert_eq!(tr.entries.len(), 1);
        assert!(tr.entries.last().unwrap().id > first_id);
        assert_eq!(tr.selected, None);
        assert_eq!(tr.next_cursor, None, "an empty next-cursor clears the cursor");
        assert_eq!(next_query(&tr).after, Some(1_700_000_000));
    }

    #[test]
    fn parsed_entry_fields() {
        let e = to_traffic_entry(&logs_api::parse_log_line(LINE_OK), 0).unwrap();
        assert_eq!(e.status, 200);
        assert_eq!(e.method, "POST");
        assert_eq!(e.client, "claude-code-cli");
        assert_eq!(e.account, "a@b.c");
        assert_eq!((e.tokens_in, e.tokens_out), (120, 30));
        assert_eq!(e.latency_ms, 1500);
        assert!(e.error.is_none());
    }

    #[test]
    fn curl_never_contains_the_management_key() {
        let e = LogEntry { method: "POST".into(), path: "/v1/messages".into(), model: "m".into(), ..Default::default() };
        let curl = curl_for("http://host:8317/", &e);
        assert!(curl.contains("'http://host:8317/v1/messages'"));
        assert!(curl.contains(CURL_KEY_PLACEHOLDER));
        assert!(curl.contains("\"model\":\"m\""));
    }

    #[test]
    fn digits_group() {
        assert_eq!(group_digits(42), "42");
        assert_eq!(group_digits(2000), "2,000");
        assert_eq!(group_digits(1_234_567), "1,234,567");
    }

    #[test]
    fn view_builds_with_entries_and_selection() {
        let t = Theme::new(crate::theme::ThemeMode::Dark, true);
        let mut s = AppState::default();
        apply_page(&mut s.traffic, &response(&[LINE_OK, LINE_429], None, false), &LogsQuery::default());
        s.traffic.selected = s.traffic.entries.last().map(|e| e.id);
        s.traffic.error_files_open = true;
        s.traffic.error_files = vec![ErrorLogFile { name: "error-1.log".into(), size: Some(2048), modified: Some(1_700_000_000) }];
        let export = export_json(&s.traffic.visible().collect::<Vec<_>>());
        assert!(export.contains("claude-code-cli"));
        let _ = header(&s, &t);
        let _ = inspector(&s, &t);
        let _ = error_files_panel(&t, &s.traffic.error_files);
    }

    #[test]
    fn stream_rows_mount_virtualised_and_select_on_press() {
        let mut rt = crate::app()
            .headless_runtime(crate::WINDOW_SIZE, rune::Env { system_dark: true, scale: 1.0 });
        rt.update(|s, _| {
            if let Some((_, scene)) = crate::SCENES.iter().find(|(n, _)| *n == "traffic") {
                scene(s);
            }
            let lines: Vec<&str> = (0..TrafficState::CAPACITY).map(|i| if i % 3 == 0 { LINE_429 } else { LINE_OK }).collect();
            apply_page(&mut s.traffic, &response(&lines, None, false), &LogsQuery::default());
        });
        rt.frame(0.0);
        let newest = rt.state.traffic.entries.last().unwrap().id;
        let oldest = rt.state.traffic.entries.iter().next().unwrap().id;
        let (x, y) = rt.find(&format!("traffic-row-{newest}")).expect("newest row mounted");
        assert!(rt.find(&format!("traffic-row-{oldest}")).is_none(), "off-screen rows are virtual");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.traffic.selected, Some(newest));
        assert!(rt.find("traffic-copy-curl").is_some(), "inspector shows actions");

        rt.update(|s, _| s.traffic.status_filter = StatusFilter::S429);
        rt.frame(0.0);
        assert!(rt.state.traffic.visible().all(|e| e.status == 429));
    }
}
