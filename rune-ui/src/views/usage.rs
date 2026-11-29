//! Usage: tokens, cost and requests over a range, grouped by client / provider / model /
//! account, with an imported-snapshot overlay and an Export / Import tray.
//!
//! Layout, top to bottom:
//!
//! - **Toolbar** (page header): group-by and range segmented controls, Refresh, and the
//!   Export / Import tray toggle. Changing a control refetches `GET /observability/usage/history`.
//! - **Tray** (when open): CSV / JSON export of the data on screen and JSON snapshot import, with
//!   an overlay-vs-replace switch.
//! - **KPI strip**: total tokens (with a cache-read / input / output ratio bar), spend (with cache
//!   savings), requests (with success rate) and latency percentiles (when the backend reports
//!   them).
//! - **Chart**: GPU-drawn stacked token bars + a smoothed cost line (or P50 / P95 latency lines),
//!   with a dashed comparison line for an overlaid snapshot. Hovering selects a bucket; the strip
//!   under the chart shows its exact numbers.
//! - **Breakdown table**: one row per group. Pressing a row cross-filters Traffic & Logs.
//!
//! Data flow: [`refresh_usage`] captures `s.session.revision`, fetches on a background task and
//! lands the answer through `AppHandle::update_if`, dropping it when the session changed or the
//! range / grouping moved on. [`finish_usage`] maps the API's normalized [`UsageSummary`] into the
//! UI-shaped [`UsageState`].

use std::cell::RefCell;

use rune::shape::{LineCap, Path, Shape};
use rune::{Align, Color, Cx, El, Icon, TextEdit, Tx, canvas_with, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, IconButton, SegmentedControl, Switch, TextInput};

use crate::api::bundle::{self, ImportedUsageSnapshot};
use crate::api::http::{ApiError, now_ms};
use crate::api::types::{
    UsageBucket, UsageGroupBy, UsageGroupSummary, UsageHistoryResult, UsageLatencySeries,
    UsageModelSummary, UsageSeries, UsageSummary, UsageTotals as ApiTotals, UsageTypeSeries,
};
use crate::state::{
    AppState, GroupBy, ImportedSnapshot, MetricMode, Route, UsagePoint, UsageRange, UsageRow,
    UsageState, UsageTotals, spawn_task,
};
use crate::theme::{Theme, Tone, icons, metrics, ty};
use crate::views::{badge, card, empty_state, fmt_cost, fmt_count, legend_item, page};

/// Plot height of the main chart, in points.
const CHART_H: f32 = 220.0;
/// Width of each y-axis label gutter.
const AXIS_W: f32 = 56.0;
/// Horizontal gridlines (excluding the baseline).
const GRID_STEPS: usize = 4;
/// Page subtitle, kept short so the header and toolbar share one line at 1280 px.
const USAGE_SUBTITLE: &str = "Tokens, cost and requests by group";
/// Message shown when the backend has usage statistics turned off.
pub const USAGE_DISABLED: &str =
    "Usage history is disabled on this server. Enable usage statistics in the proxy config to \
     record tokens and cost.";

static CHEVRON_LEFT: Icon = Icon {
    name: "cpamc-chevron-left",
    view: 24.0,
    body: r#"<path d="M15 5l-7 7 7 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static CHEVRON_RIGHT: Icon = Icon {
    name: "cpamc-chevron-right",
    view: 24.0,
    body: r#"<path d="M9 5l7 7-7 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

// ---------------------------------------------------------------------------------------------
// Data: fetch, map, export, import
// ---------------------------------------------------------------------------------------------

/// The last normalized summary from the backend, kept so exports stay lossless (cache-write,
/// reasoning, per-group series and per-model detail are not part of the UI-shaped state). Only
/// handlers on the UI thread touch it, and it is keyed so a stale entry is never exported.
struct LiveSummary {
    revision: u64,
    range: UsageRange,
    group_by: GroupBy,
    summary: UsageSummary,
}

thread_local! {
    static LIVE_SUMMARY: RefCell<Option<LiveSummary>> = const { RefCell::new(None) };
}

fn remember_summary(entry: Option<LiveSummary>) {
    LIVE_SUMMARY.with(|cell| *cell.borrow_mut() = entry);
}

/// Drops the cached live usage summary on logout.
pub fn clear_cache() {
    remember_summary(None);
}

fn cached_summary(revision: u64, range: UsageRange, group_by: GroupBy) -> Option<UsageSummary> {
    LIVE_SUMMARY.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|c| c.revision == revision && c.range == range && c.group_by == group_by)
            .map(|c| c.summary.clone())
    })
}

/// UI grouping → API grouping (same order, same meaning).
pub fn api_group_by(g: GroupBy) -> UsageGroupBy {
    match g {
        GroupBy::Client => UsageGroupBy::Client,
        GroupBy::Provider => UsageGroupBy::Provider,
        GroupBy::Model => UsageGroupBy::Model,
        GroupBy::Account => UsageGroupBy::Account,
    }
}

/// API grouping → UI grouping.
pub fn ui_group_by(g: UsageGroupBy) -> GroupBy {
    match g {
        UsageGroupBy::Client => GroupBy::Client,
        UsageGroupBy::Provider => GroupBy::Provider,
        UsageGroupBy::Model => GroupBy::Model,
        UsageGroupBy::Account => GroupBy::Account,
    }
}

/// `days` query parameter for a range.
pub fn range_days(r: UsageRange) -> u32 {
    (r.hours() / 24).max(1)
}

/// Non-negative, finite counts only.
fn count(v: f64) -> u64 {
    if v.is_finite() && v > 0.0 { v.round() as u64 } else { 0 }
}

fn money(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

/// Fetches usage for the current range and grouping. Safe to call from any handler: the answer
/// is dropped when the session (revision) changed or the user picked another range / grouping
/// meanwhile, and `ApiError::StaleConnection` is ignored silently.
pub fn refresh_usage(s: &mut AppState) {
    if !s.session.connected() {
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let revision = s.session.revision;
    let client = s.session.client.clone();
    let (range, group_by) = (s.usage.range, s.usage.group_by);
    s.usage.request_id = s.usage.request_id.wrapping_add(1);
    let request_id = s.usage.request_id;
    s.usage.loading = true;
    s.usage.error = None;
    spawn_task(async move {
        let result = crate::api::usage::get_usage_history(
            &client,
            range_days(range),
            api_group_by(group_by),
            None,
        )
        .await;
        handle.update_if(move |s: &mut AppState, _tx: &mut Tx| {
            finish_usage(s, revision, request_id, range, group_by, result)
        });
    });
}

/// Lands a usage answer. Returns whether state changed (so stale answers cost no frame).
///
/// `request_id` is the value of `s.usage.request_id` when the request started: an answer whose id
/// no longer matches was superseded by a later refresh (even for the same range and grouping, the
/// ABA case) and is dropped.
pub fn finish_usage(
    s: &mut AppState,
    revision: u64,
    request_id: u64,
    range: UsageRange,
    group_by: GroupBy,
    result: Result<UsageHistoryResult, ApiError>,
) -> bool {
    if !s.session.is_current(revision) {
        return false;
    }
    // A newer refresh owns `loading` and will land its own answer.
    if s.usage.request_id != request_id {
        return false;
    }
    // A newer request for another range / grouping is in flight; it owns `loading`.
    if s.usage.range != range || s.usage.group_by != group_by {
        return false;
    }
    let u = &mut s.usage;
    u.loading = false;
    match result {
        Err(e) if e.is_stale() => {}
        Err(e) => u.error = Some(e.to_string()),
        Ok(UsageHistoryResult { enabled: false, .. }) => {
            apply_summary(u, &UsageSummary::default());
            u.error = Some(USAGE_DISABLED.to_owned());
            remember_summary(None);
        }
        Ok(UsageHistoryResult { summary, .. }) => {
            let summary = summary.unwrap_or_default();
            apply_summary(u, &summary);
            u.updated_at = Some(now_ms() / 1000);
            remember_summary(Some(LiveSummary { revision, range, group_by, summary }));
        }
    }
    true
}

/// Replaces the live series, rows and totals with `summary`.
pub fn apply_summary(u: &mut UsageState, summary: &UsageSummary) {
    u.series = points_from_summary(summary);
    u.rows = rows_from_summary(summary);
    u.totals = totals_from_summary(summary);
    let latency = summary.series.latency.as_ref().filter(|l| has_latency(l));
    u.series_p50_ms = latency.map(|l| l.p50_ms.clone()).unwrap_or_default();
    u.series_p95_ms = latency.map(|l| l.p95_ms.clone()).unwrap_or_default();
    u.hover_bucket = None;
    u.error = None;
}

fn has_latency(l: &UsageLatencySeries) -> bool {
    l.p50_ms.iter().chain(&l.p95_ms).any(|v| v.is_finite() && *v > 0.0)
}

/// One chart point per bucket. Input folds in cache writes (billed input), as the web UI does.
pub fn points_from_summary(summary: &UsageSummary) -> Vec<UsagePoint> {
    let s = &summary.series;
    let at = |v: &[f64], i: usize| v.get(i).copied().unwrap_or(0.0);
    s.buckets
        .iter()
        .enumerate()
        .map(|(i, ms)| UsagePoint {
            ts: ms.div_euclid(1000),
            cache_read: count(at(&s.types.cache_read, i)),
            input: count(at(&s.types.input, i) + at(&s.types.cache_write, i)),
            output: count(at(&s.types.output, i)),
            requests: count(at(&s.requests, i)),
            cost: s.cost.values().map(|c| money(at(c, i))).sum(),
        })
        .collect()
}

/// One breakdown row per group, biggest token users first.
pub fn rows_from_summary(summary: &UsageSummary) -> Vec<UsageRow> {
    let mut rows: Vec<UsageRow> = summary
        .groups
        .iter()
        .map(|g| {
            let top_model = g
                .models
                .iter()
                .filter(|m| !m.model.trim().is_empty())
                .max_by(|a, b| a.tokens.total_cmp(&b.tokens))
                .map(|m| m.model.clone());
            UsageRow {
                key: g.key.clone(),
                label: if g.key.trim().is_empty() { "(unknown)".to_owned() } else { g.key.clone() },
                top_model,
                requests: count(g.totals.requests),
                cache_read: count(g.totals.cache_read),
                input: count(g.totals.uncached_input + g.totals.cache_write),
                output: count(g.totals.output),
                cost: money(g.totals.cost),
                p50_ms: None,
                p95_ms: None,
            }
        })
        .collect();
    rows.sort_by(|a, b| row_tokens(b).cmp(&row_tokens(a)).then_with(|| a.label.cmp(&b.label)));
    rows
}

/// Totals; percentiles are the request-weighted mean of the per-bucket values (an estimate:
/// exact range percentiles need the raw samples, which the backend does not send).
pub fn totals_from_summary(summary: &UsageSummary) -> UsageTotals {
    let t = &summary.totals;
    let latency = summary.series.latency.as_ref().filter(|l| has_latency(l));
    let weights = &summary.series.requests;
    UsageTotals {
        requests: count(t.requests),
        failed: count(t.failed.min(t.requests)),
        sessions: count(t.sessions),
        cache_read: count(t.cache_read),
        input: count(t.uncached_input + t.cache_write),
        output: count(t.output),
        cost: money(t.cost),
        cache_savings: money(t.cache_savings),
        p50_ms: latency.and_then(|l| weighted_mean(&l.p50_ms, weights)),
        p95_ms: latency.and_then(|l| weighted_mean(&l.p95_ms, weights)),
    }
}

/// Mean of the positive values, weighted by `weights` (or unweighted when no weights apply).
fn weighted_mean(values: &[f64], weights: &[f64]) -> Option<f64> {
    let mut sum = 0.0;
    let mut total = 0.0;
    for (i, v) in values.iter().enumerate() {
        if !(v.is_finite() && *v > 0.0) {
            continue;
        }
        let w = weights.get(i).copied().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(1.0);
        sum += v * w;
        total += w;
    }
    (total > 0.0).then(|| sum / total)
}

fn row_tokens(r: &UsageRow) -> u64 {
    r.cache_read + r.input + r.output
}

fn point_tokens(p: &UsagePoint) -> u64 {
    p.cache_read + p.input + p.output
}

fn total_tokens(t: &UsageTotals) -> u64 {
    t.cache_read + t.input + t.output
}

/// The UI-shaped snapshot for an imported export.
pub fn snapshot_from_import(imported: &ImportedUsageSnapshot, now_s: i64) -> ImportedSnapshot {
    let summary = &imported.summary;
    // Char-based so a malformed (multi-byte) timestamp can never split a UTF-8 sequence.
    let exported = if imported.exported_at.trim().is_empty() {
        "unknown date".to_owned()
    } else {
        imported.exported_at.chars().take(16).collect::<String>().replace('T', " ")
    };
    ImportedSnapshot {
        name: format!("By {} · exported {exported}", ui_group_by(summary.group_by).label().to_lowercase()),
        imported_at: now_s,
        series: points_from_summary(summary),
        rows: rows_from_summary(summary),
        totals: totals_from_summary(summary),
    }
}

/// Rebuilds an API summary from UI-shaped data, for exports when the lossless live summary is
/// not available (imported data on screen). Per-group series collapse into one `all` series.
pub fn summary_from_parts(
    group_by: GroupBy,
    series: &[UsagePoint],
    rows: &[UsageRow],
    totals: &UsageTotals,
    p50: &[f64],
    p95: &[f64],
) -> UsageSummary {
    let f = |v: u64| v as f64;
    let sub_daily = series.windows(2).next().is_some_and(|w| is_sub_daily_step(w[1].ts - w[0].ts));
    let step_ms = series.windows(2).next().map_or(86_400_000, |w| (w[1].ts - w[0].ts).max(1) * 1000);
    let mut buckets: Vec<i64> = Vec::with_capacity(series.len());
    for p in series {
        let ms = p.ts * 1000;
        // Validation demands strictly increasing buckets.
        let ms = buckets.last().map_or(ms, |last| ms.max(last + 1));
        buckets.push(ms);
    }
    let row_total: u64 = rows.iter().map(row_tokens).sum();
    let latency = (!p50.is_empty() && p50.len() == series.len() && p95.len() == series.len())
        .then(|| UsageLatencySeries { p50_ms: p50.to_vec(), p95_ms: p95.to_vec() });
    UsageSummary {
        from: buckets.first().copied().unwrap_or(0),
        to: buckets.last().map_or(0, |last| last + step_ms),
        group_by: api_group_by(group_by),
        bucket: if sub_daily { UsageBucket::Hour } else { UsageBucket::Day },
        totals: ApiTotals {
            tokens: f(total_tokens(totals)),
            uncached_input: f(totals.input),
            cache_read: f(totals.cache_read),
            output: f(totals.output),
            requests: f(totals.requests),
            failed: f(totals.failed.min(totals.requests)),
            sessions: f(totals.sessions),
            cost: totals.cost,
            cache_savings: totals.cache_savings,
            ..ApiTotals::default()
        },
        groups: rows
            .iter()
            .map(|r| UsageGroupSummary {
                key: r.key.clone(),
                totals: ApiTotals {
                    tokens: f(row_tokens(r)),
                    uncached_input: f(r.input),
                    cache_read: f(r.cache_read),
                    output: f(r.output),
                    requests: f(r.requests),
                    cost: r.cost,
                    ..ApiTotals::default()
                },
                share: if row_total > 0 { row_tokens(r) as f64 / row_total as f64 } else { 0.0 },
                models: r
                    .top_model
                    .iter()
                    .map(|m| UsageModelSummary { model: m.clone(), ..UsageModelSummary::default() })
                    .collect(),
            })
            .collect(),
        series: UsageSeries {
            groups: if series.is_empty() {
                Default::default()
            } else {
                [("all".to_owned(), series.iter().map(|p| f(point_tokens(p))).collect())].into()
            },
            cost: if series.is_empty() {
                Default::default()
            } else {
                [("all".to_owned(), series.iter().map(|p| p.cost).collect())].into()
            },
            types: UsageTypeSeries {
                input: series.iter().map(|p| f(p.input)).collect(),
                cache_read: series.iter().map(|p| f(p.cache_read)).collect(),
                cache_write: vec![0.0; series.len()],
                output: series.iter().map(|p| f(p.output)).collect(),
            },
            requests: series.iter().map(|p| f(p.requests)).collect(),
            latency,
            buckets,
        },
    }
}

/// The data on screen as an API summary: the cached live summary when it matches, otherwise a
/// rebuild from UI state (imported snapshot in replace mode, or live data without a cache).
fn export_summary(s: &AppState) -> UsageSummary {
    let u = &s.usage;
    match u.imported.as_ref().filter(|_| !u.overlay_imported) {
        Some(imp) => summary_from_parts(u.group_by, &imp.series, &imp.rows, &imp.totals, &[], &[]),
        None => cached_summary(s.session.revision, u.range, u.group_by).unwrap_or_else(|| {
            summary_from_parts(u.group_by, &u.series, &u.rows, &u.totals, &u.series_p50_ms, &u.series_p95_ms)
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportKind {
    Csv,
    Json,
}

fn fmt_bytes(n: usize) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn export(s: &mut AppState, tx: &mut Tx, kind: ExportKind) {
    let summary = export_summary(s);
    if summary.groups.is_empty() && summary.series.buckets.is_empty() {
        s.toast(Tone::Warn, "Nothing to export yet. Refresh usage first.");
        return;
    }
    let (content, ext, mime, detail) = match kind {
        ExportKind::Csv => (
            bundle::export_usage_csv(&summary),
            "csv",
            "text/csv;charset=utf-8",
            format!("{} rows", summary.groups.len() + 1),
        ),
        ExportKind::Json => match bundle::export_usage_json(&summary) {
            Ok(json) => (
                json,
                "json",
                "application/json",
                format!("{} groups · {} buckets", summary.groups.len(), summary.series.buckets.len()),
            ),
            Err(e) => {
                s.toast(Tone::Err, format!("Export failed: {e}"));
                return;
            }
        },
    };
    let filename =
        bundle::export_filename(&format!("usage-{}", summary.group_by.as_str()), ext, now_ms());
    let size = fmt_bytes(content.len());
    deliver_export(s, tx, &filename, mime, content, &detail, &size);
}

#[cfg(target_arch = "wasm32")]
fn deliver_export(
    s: &mut AppState,
    _tx: &mut Tx,
    filename: &str,
    mime: &str,
    content: String,
    detail: &str,
    size: &str,
) {
    match bundle::trigger_browser_download(filename, mime, &content) {
        Ok(()) => s.toast(Tone::Ok, format!("Downloaded {filename} · {detail} · {size}")),
        Err(e) => s.toast(Tone::Err, format!("Download failed: {e}")),
    }
}

/// Native: no browser download; the export goes to the clipboard so it can be pasted anywhere
/// (including back into Import).
#[cfg(not(target_arch = "wasm32"))]
fn deliver_export(
    s: &mut AppState,
    tx: &mut Tx,
    filename: &str,
    _mime: &str,
    content: String,
    detail: &str,
    size: &str,
) {
    tx.copy(content);
    s.toast(Tone::Ok, format!("{filename} copied to clipboard · {detail} · {size}"));
}

fn truncate_message(msg: String, max: usize) -> String {
    if msg.chars().count() <= max {
        return msg;
    }
    let mut out: String = msg.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Imports the pasted snapshot JSON into `s.usage.imported`.
pub fn import_snapshot(s: &mut AppState) {
    let raw = s.usage.import_input.text.trim().to_owned();
    if raw.is_empty() {
        s.toast(Tone::Warn, "Paste a usage snapshot JSON first.");
        return;
    }
    match bundle::import_usage_json(&raw) {
        Ok(imported) => {
            let snapshot = snapshot_from_import(&imported, now_ms() / 1000);
            let snapshot_group = ui_group_by(imported.summary.group_by);
            let msg = format!(
                "Imported snapshot · {} groups · {} buckets",
                imported.metadata.group_count, imported.metadata.bucket_count
            );
            s.usage.imported = Some(snapshot);
            s.usage.import_input = TextEdit::new("");
            s.usage.hover_bucket = None;
            s.toast(Tone::Ok, msg);
            if snapshot_group != s.usage.group_by {
                s.toast(
                    Tone::Info,
                    format!(
                        "Snapshot is grouped by {}; the live view groups by {}.",
                        snapshot_group.label().to_lowercase(),
                        s.usage.group_by.label().to_lowercase()
                    ),
                );
            }
        }
        Err(e) => s.toast(Tone::Err, truncate_message(format!("Import failed: {e}"), 180)),
    }
}

// ---------------------------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------------------------

fn fmt_pct(x: f64) -> String {
    if !x.is_finite() || x <= 0.0 {
        "0%".to_owned()
    } else if x < 0.01 {
        "<1%".to_owned()
    } else {
        format!("{:.0}%", x * 100.0)
    }
}

fn fmt_rate(x: f64) -> String {
    if x >= 0.9995 { "100%".to_owned() } else { format!("{:.1}%", x * 100.0) }
}

fn fmt_ms(ms: f64) -> String {
    if ms < 1000.0 { format!("{ms:.0} ms") } else { format!("{:.2} s", ms / 1000.0) }
}

fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

/// Seconds in a day: any bucket step shorter than this is sub-daily (hourly, 2 h, 6 h, …).
const DAY_SECS: i64 = 86_400;

fn is_sub_daily_step(step_secs: i64) -> bool {
    step_secs > 0 && step_secs < DAY_SECS
}

/// Bucket width in seconds: the first gap between buckets, or the range's default when there is
/// only one bucket (hourly for 24 h, daily otherwise).
fn bucket_step(series: &[UsagePoint], range: UsageRange) -> i64 {
    series
        .windows(2)
        .next()
        .map(|w| w[1].ts - w[0].ts)
        .filter(|step| *step > 0)
        .unwrap_or(if range == UsageRange::H24 { 3600 } else { DAY_SECS })
}

/// Whether the series has sub-daily buckets (time-of-day labels instead of dates).
fn is_sub_daily(series: &[UsagePoint], range: UsageRange) -> bool {
    is_sub_daily_step(bucket_step(series, range))
}

/// Human description of the bucket width: `hourly`, `2h`, `15-min`, `daily`, `7-day`.
fn step_label(step_secs: i64) -> String {
    match step_secs {
        s if s <= 0 => "daily".to_owned(),
        s if s < 3600 => format!("{}-min", (s / 60).max(1)),
        3600 => "hourly".to_owned(),
        s if s < DAY_SECS && s % 3600 == 0 => format!("{}h", s / 3600),
        s if s < DAY_SECS => format!("{}-min", s / 60),
        DAY_SECS => "daily".to_owned(),
        s if s % DAY_SECS == 0 => format!("{}-day", s / DAY_SECS),
        _ => "daily".to_owned(),
    }
}

/// Bucket start in local time: `Nov 28, 14:00` for sub-daily data, `Fri Nov 28` for daily.
fn bucket_label(ts: i64, sub_daily: bool) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(ts, 0).single() {
        Some(d) if sub_daily => d.format("%b %-d, %H:%M").to_string(),
        Some(d) => d.format("%a %b %-d").to_string(),
        None => "—".to_owned(),
    }
}

fn short_bucket_label(ts: i64, sub_daily: bool) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(ts, 0).single() {
        Some(d) if sub_daily => d.format("%H:%M").to_string(),
        Some(d) => d.format("%b %-d").to_string(),
        None => "—".to_owned(),
    }
}

/// Rounds up to 1 / 2 / 2.5 / 5 × 10ⁿ so gridline labels stay clean.
pub fn nice_ceil(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        return 1.0;
    }
    let base = 10f64.powf(v.log10().floor());
    let f = v / base;
    let n = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 2.5 {
        2.5
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    n * base
}

// ---------------------------------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------------------------------

fn lerp(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// A dashed polyline (Rune strokes are solid; dashes are short butt-capped segments).
fn dashed(mut shape: Shape, pts: &[[f32; 2]], dash: f32, gap: f32, width: f32, color: Color) -> Shape {
    let mut on = true;
    let mut left = dash;
    for seg in pts.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        if !len.is_finite() || len <= 0.0 {
            continue;
        }
        let mut at = 0.0;
        while at < len {
            let step = left.min(len - at);
            if on {
                shape = shape.line(lerp(a, b, at / len), lerp(a, b, (at + step) / len), width, LineCap::Butt, color);
            }
            at += step;
            left -= step;
            if left <= 1e-3 {
                on = !on;
                left = if on { dash } else { gap };
            }
        }
    }
    shape
}

/// Catmull-Rom spline through `pts` as cubic Béziers, control points clamped to `[0, h]` so the
/// curve never dips below the baseline.
fn smooth_path(pts: &[[f32; 2]], h: f32) -> Path {
    let mut path = Path::new().move_to(pts[0]);
    let n = pts.len();
    for i in 0..n.saturating_sub(1) {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(n - 1)];
        let c1 = [p1[0] + (p2[0] - p0[0]) / 6.0, (p1[1] + (p2[1] - p0[1]) / 6.0).clamp(0.0, h)];
        let c2 = [p2[0] - (p3[0] - p1[0]) / 6.0, (p2[1] - (p3[1] - p1[1]) / 6.0).clamp(0.0, h)];
        path = path.cubic_to(c1, c2, p2);
    }
    path
}

fn smooth_line(shape: Shape, pts: &[[f32; 2]], h: f32, width: f32, color: Color) -> Shape {
    match pts.len() {
        0 => shape,
        1 => shape.rounded_rect([pts[0][0] - 2.5, pts[0][1] - 2.5, 5.0, 5.0], 2.5, color),
        _ => shape.stroke_path(&smooth_path(pts, h), width, LineCap::Round, color),
    }
}

fn dots(mut shape: Shape, pts: &[[f32; 2]], r: f32, color: Color) -> Shape {
    for p in pts {
        shape = shape.rounded_rect([p[0] - r, p[1] - r, r * 2.0, r * 2.0], r, color);
    }
    shape
}

/// Background gridlines: dashed at each step, solid baseline.
fn grid(mut shape: Shape, w: f32, h: f32, color: Color) -> Shape {
    for i in 0..GRID_STEPS {
        let y = (h * i as f32 / GRID_STEPS as f32).round() + 0.5;
        shape = dashed(shape, &[[0.0, y], [w, y]], 3.0, 4.0, 1.0, color);
    }
    shape.line([0.0, h - 0.5], [w, h - 0.5], 1.0, LineCap::Butt, color)
}

/// Bucket slot geometry: (slot width, bar width).
fn slots(w: f32, n: usize) -> (f32, f32) {
    let slot = w / n.max(1) as f32;
    (slot, (slot * 0.62).clamp(1.0, 28.0))
}

/// A proportional horizontal stacked bar (KPI ratio and table share bars).
fn ratio_bar(parts: Vec<(f64, Color)>, track: Color, h: f32) -> El {
    canvas_with(move |[w, bh], _| {
        let r = bh / 2.0;
        let mut shape = Shape::new().rounded_rect([0.0, 0.0, w, bh], r, track);
        let total: f64 = parts.iter().map(|(v, _)| v.max(0.0)).sum();
        if total <= 0.0 {
            return shape;
        }
        let visible: Vec<(f32, Color)> = parts
            .iter()
            .filter(|(v, _)| *v > 0.0)
            .map(|(v, c)| ((*v / total) as f32 * w, *c))
            .collect();
        let gap = if visible.len() > 1 { 2.0 } else { 0.0 };
        let mut x = 0.0;
        let last = visible.len().saturating_sub(1);
        for (i, (seg, color)) in visible.iter().enumerate() {
            let seg_w = (seg - if i < last { gap } else { 0.0 }).max(1.0);
            let left = if i == 0 { r } else { 0.0 };
            let right = if i == last { r } else { 0.0 };
            shape = shape.rounded_rect_corners([x, 0.0, seg_w, bh], [left, right, right, left], *color);
            x += seg;
        }
        shape
    })
    .w_full()
    .h(h)
    .a11y_hidden()
}

/// Stacked token bars + cost line + optional imported comparison line.
struct TokenChart {
    stacks: Vec<[f32; 3]>,
    costs: Vec<f32>,
    overlay: Option<Vec<f32>>,
    max_tokens: f32,
    max_cost: f32,
    selected: Option<usize>,
    colors: [Color; 3],
    cost: Color,
    overlay_color: Color,
    grid: Color,
    highlight: Color,
}

impl TokenChart {
    fn draw(&self, w: f32, h: f32) -> Shape {
        let n = self.stacks.len();
        let (slot, bar) = slots(w, n);
        let mut shape = Shape::new();
        if let Some(i) = self.selected.filter(|i| *i < n) {
            shape = shape.rounded_rect([i as f32 * slot + 1.0, 0.0, (slot - 2.0).max(1.0), h], 4.0, self.highlight);
        }
        shape = grid(shape, w, h, self.grid);
        let scale = if self.max_tokens > 0.0 { h / self.max_tokens } else { 0.0 };
        for (i, stack) in self.stacks.iter().enumerate() {
            let x = i as f32 * slot + (slot - bar) / 2.0;
            let mut y = h;
            let top = stack.iter().rposition(|v| *v > 0.0);
            for (k, v) in stack.iter().enumerate() {
                let bh = v * scale;
                if bh <= 0.0 {
                    continue;
                }
                y -= bh;
                let r = if Some(k) == top { (bar / 2.0).min(3.0).min(bh) } else { 0.0 };
                shape = shape.rounded_rect_corners([x, y, bar, bh.max(0.75)], [r, r, 0.0, 0.0], self.colors[k]);
            }
        }
        if let Some(overlay) = self.overlay.as_ref().filter(|o| !o.is_empty()) {
            let m = overlay.len();
            let ostep = w / m as f32;
            let pts: Vec<[f32; 2]> = overlay
                .iter()
                .enumerate()
                .map(|(i, v)| [i as f32 * ostep + ostep / 2.0, h - v * scale])
                .collect();
            shape = if pts.len() == 1 {
                dots(shape, &pts, 2.5, self.overlay_color)
            } else {
                dashed(shape, &pts, 5.0, 4.0, 1.5, self.overlay_color)
            };
        }
        if self.max_cost > 0.0 && self.costs.iter().any(|c| *c > 0.0) {
            // `max_cost` already carries the headroom (`nice_ceil(raw / 0.92)`) and is the top
            // axis label, so plotting against it keeps the curve on the labelled gridlines.
            let cscale = h / self.max_cost;
            let pts: Vec<[f32; 2]> = self
                .costs
                .iter()
                .enumerate()
                .map(|(i, c)| [i as f32 * slot + slot / 2.0, h - c * cscale])
                .collect();
            shape = smooth_line(shape, &pts, h, 2.0, self.cost);
            if n <= 48 {
                shape = dots(shape, &pts, 2.0, self.cost);
            }
            if let Some(p) = self.selected.and_then(|i| pts.get(i)) {
                shape = dots(shape, &[*p], 4.0, self.cost);
            }
        }
        shape
    }
}

/// P50 / P95 latency lines with a shaded band between them.
struct LatencyChart {
    p50: Vec<f32>,
    p95: Vec<f32>,
    max: f32,
    selected: Option<usize>,
    p50_color: Color,
    p95_color: Color,
    grid: Color,
    highlight: Color,
}

impl LatencyChart {
    fn draw(&self, w: f32, h: f32) -> Shape {
        let n = self.p50.len().max(self.p95.len());
        let (slot, _) = slots(w, n);
        let mut shape = Shape::new();
        if let Some(i) = self.selected.filter(|i| *i < n) {
            shape = shape.rounded_rect([i as f32 * slot + 1.0, 0.0, (slot - 2.0).max(1.0), h], 4.0, self.highlight);
        }
        shape = grid(shape, w, h, self.grid);
        // `max` already includes headroom and labels the top gridline.
        let scale = if self.max > 0.0 { h / self.max } else { 0.0 };
        let pts = |vals: &[f32]| -> Vec<[f32; 2]> {
            vals.iter().enumerate().map(|(i, v)| [i as f32 * slot + slot / 2.0, h - v * scale]).collect()
        };
        let (p50, p95) = (pts(&self.p50), pts(&self.p95));
        if p50.len() == p95.len() && p50.len() > 1 {
            let mut band = p95.clone();
            band.extend(p50.iter().rev());
            shape = shape.fill(band, self.p95_color.alpha(0.14));
        }
        shape = smooth_line(shape, &p95, h, 2.0, self.p95_color);
        shape = smooth_line(shape, &p50, h, 2.0, self.p50_color);
        if let Some(i) = self.selected {
            for (line, color) in [(&p50, self.p50_color), (&p95, self.p95_color)] {
                if let Some(p) = line.get(i) {
                    shape = dots(shape, &[*p], 3.5, color);
                }
            }
        }
        shape
    }
}

/// Faint illustrative curves behind the latency placeholder.
fn ghost_latency(w: f32, h: f32, p50: Color, p95: Color, grid_color: Color) -> Shape {
    let n = 24;
    let pts = |base: f32, amp: f32, phase: f32| -> Vec<[f32; 2]> {
        (0..n)
            .map(|i| {
                let x = w * (i as f32 + 0.5) / n as f32;
                let y = h * (base + amp * ((i as f32 * 0.55 + phase).sin() * 0.6 + (i as f32 * 0.21).cos() * 0.4));
                [x, y]
            })
            .collect()
    };
    let hi = pts(0.32, 0.09, 0.4);
    let lo = pts(0.66, 0.05, 1.3);
    let mut band = hi.clone();
    band.extend(lo.iter().rev());
    let shape = grid(Shape::new(), w, h, grid_color).fill(band, p95.alpha(0.06));
    let shape = dashed(shape, &hi, 6.0, 5.0, 1.5, p95.alpha(0.35));
    dashed(shape, &lo, 6.0, 5.0, 1.5, p50.alpha(0.35))
}

// ---------------------------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------------------------

/// What the page shows: live data, or an imported snapshot replacing it, plus an optional
/// overlaid snapshot.
struct Shown<'a> {
    series: &'a [UsagePoint],
    rows: &'a [UsageRow],
    totals: &'a UsageTotals,
    p50: &'a [f64],
    p95: &'a [f64],
    /// An imported snapshot replaces live data.
    replaced: Option<&'a ImportedSnapshot>,
    /// An imported snapshot drawn over live data.
    overlay: Option<&'a ImportedSnapshot>,
}

fn shown(u: &UsageState) -> Shown<'_> {
    match &u.imported {
        Some(imp) if !u.overlay_imported => Shown {
            series: &imp.series,
            rows: &imp.rows,
            totals: &imp.totals,
            p50: &[],
            p95: &[],
            replaced: Some(imp),
            overlay: None,
        },
        imported => Shown {
            series: &u.series,
            rows: &u.rows,
            totals: &u.totals,
            p50: &u.series_p50_ms,
            p95: &u.series_p95_ms,
            replaced: None,
            overlay: imported.as_ref(),
        },
    }
}

pub fn view(s: &AppState, _cx: &mut Cx<AppState>, t: &Theme, _layer: &mut Vec<El>) -> El {
    let u = &s.usage;
    let data = shown(u);

    let mut body = col().key("usage-body").w_full().gap(metrics::GAP);
    body = body.child(status_line(s, t, &data));
    if let Some(err) = &u.error {
        body = body.child(error_banner(t, err));
    }
    if u.tray_open {
        body = body.child(tray(s, t));
    }
    body = body.child(kpis(t, &data));
    body = body.child(chart_card(s, t, &data));
    body = body.child(breakdown(s, t, &data));

    // A shorter subtitle than the route default so the toolbar fits beside it at 1280 px.
    page(t, "usage", Route::Usage.title(), USAGE_SUBTITLE, Some(toolbar(s, t)), body)
}

fn toolbar(s: &AppState, t: &Theme) -> El {
    let u = &s.usage;
    let ranges = UsageRange::ALL.map(UsageRange::label);
    let groups = GroupBy::ALL.map(GroupBy::label);
    row()
        .key("usage-toolbar")
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .justify_end()
        .flex_wrap()
        .child(
            SegmentedControl::new(&groups, Some(u.group_by.index()))
                .fit()
                .label("Group by")
                .on_pick(|s: &mut AppState, i, _: &mut Tx| {
                    let g = GroupBy::ALL[i.min(GroupBy::ALL.len() - 1)];
                    if s.usage.group_by != g {
                        s.usage.group_by = g;
                        refresh_usage(s);
                    }
                })
                .build(&t.k)
                .key("usage-group-by"),
        )
        .child(
            SegmentedControl::new(&ranges, Some(u.range.index()))
                .fit()
                .label("Range")
                .on_pick(|s: &mut AppState, i, _: &mut Tx| {
                    let r = UsageRange::ALL[i.min(UsageRange::ALL.len() - 1)];
                    if s.usage.range != r {
                        s.usage.range = r;
                        refresh_usage(s);
                    }
                })
                .build(&t.k)
                .key("usage-range"),
        )
        .child(
            Button::new(if u.loading { "Refreshing" } else { "Refresh" })
                .icon(&icons::REFRESH)
                .variant(if u.loading { ButtonVariant::Loading } else { ButtonVariant::Neutral })
                .disabled(u.loading)
                .help("Reload usage for this range")
                .on_press(refresh_usage)
                .build(&t.k)
                .key("usage-refresh"),
        )
        .child(
            Button::new("Data")
                .icon(&icons::DOWNLOAD)
                .variant(if u.tray_open { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
                .expanded(u.tray_open)
                .on_press(|s: &mut AppState| s.usage.tray_open ^= true)
                .build(&t.k)
                .key("usage-tray-toggle"),
        )
}

fn status_line(s: &AppState, t: &Theme, data: &Shown) -> El {
    let u = &s.usage;
    let p = &t.p;
    let step = bucket_step(data.series, u.range);
    let mut parts: Vec<String> = Vec::new();
    match data.replaced {
        Some(imp) => parts.push(format!("Showing imported snapshot ({})", imp.name)),
        None => {
            if u.loading {
                parts.push("Loading…".to_owned());
            } else if let Some(at) = u.updated_at {
                parts.push(format!("Updated {}", bucket_label(at, true)));
            } else {
                parts.push("Not loaded yet".to_owned());
            }
        }
    }
    if !data.series.is_empty() {
        parts.push(format!("{} {} buckets", data.series.len(), step_label(step)));
    }
    parts.push(format!("Last {}", u.range.label()));
    let mut line = row()
        .key("usage-status")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            el().size(6.0, 6.0)
                .radius(3.0)
                .fill(if u.loading { p.warn.fg } else if u.error.is_some() { p.err.fg } else { p.ok.fg })
                .a11y_hidden(),
        )
        .child(text(parts.join(" · ")).font(ty::SMALL).color(p.text_muted).truncate().min_w(0.0).shrink());
    if let Some(imp) = data.overlay {
        line = line.child(spacer()).child(badge(t, format!("Overlay: {}", imp.name), Tone::Info));
    }
    line
}

fn error_banner(t: &Theme, err: &str) -> El {
    let st = t.p.tone(Tone::Err);
    row()
        .key("usage-error")
        .w_full()
        .gap(10.0)
        .padding(12.0)
        .center_y()
        .radius(metrics::CARD_RADIUS)
        .fill(st.bg)
        .border(metrics::BORDER, st.border)
        .child(text(err.to_owned()).font(ty::BODY).color(st.fg).wrap().grow(1.0).min_w(0.0))
        .child(
            Button::new("Retry")
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Outline)
                .on_press(refresh_usage)
                .build(&t.k)
                .key("usage-retry"),
        )
}

fn tray(s: &AppState, t: &Theme) -> El {
    let u = &s.usage;
    let p = &t.p;
    let section = |title: &str, sub: &str| {
        col()
            .gap(2.0)
            .child(text(title.to_owned()).font(ty::TITLE).color(p.text))
            .child(text(sub.to_owned()).font(ty::SMALL).color(p.text_muted).wrap())
    };

    let export_hint = if cfg!(target_arch = "wasm32") {
        "Download the data on screen. CSV has one row per group; JSON is a versioned, re-importable snapshot."
    } else {
        "Copy the data on screen to the clipboard. CSV has one row per group; JSON is a versioned, re-importable snapshot."
    };
    let export_col = col()
        .key("usage-export")
        .grow(1.0)
        .min_w(260.0)
        .gap(10.0)
        .child(section("Export", export_hint))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Export CSV")
                        .icon(&icons::DOWNLOAD)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| export(s, tx, ExportKind::Csv))
                        .build(&t.k)
                        .key("usage-export-csv"),
                )
                .child(
                    Button::new("Export JSON")
                        .icon(&icons::DOWNLOAD)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| export(s, tx, ExportKind::Json))
                        .build(&t.k)
                        .key("usage-export-json"),
                ),
        );

    let has_input = !u.import_input.text.trim().is_empty();
    let mut import_col = col()
        .key("usage-import")
        .grow(1.0)
        .min_w(320.0)
        .gap(10.0)
        .child(section(
            "Import snapshot",
            "Paste a JSON snapshot exported from this page to compare it with live data or view it offline.",
        ))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    row().grow(1.0).min_w(0.0).child(
                        TextInput::new(&u.import_input)
                            .label("Snapshot JSON")
                            .placeholder("{\"format\":\"cpamc_usage_snapshot_v1\", …}")
                            .width(None)
                            .leading_icon(&icons::UPLOAD)
                            .on_edit(|s: &mut AppState| &mut s.usage.import_input)
                            .on_submit(|s: &mut AppState, _: &mut Tx| import_snapshot(s))
                            .build(&t.k)
                            .key("usage-import-input"),
                    ),
                )
                .child(
                    Button::new("Import JSON")
                        .icon(&icons::UPLOAD)
                        .variant(ButtonVariant::Contrast)
                        .disabled(!has_input)
                        .on_press(import_snapshot)
                        .build(&t.k)
                        .key("usage-import-json"),
                ),
        );
    if let Some(imp) = &u.imported {
        import_col = import_col.child(
            row()
                .key("usage-imported")
                .w_full()
                .gap(10.0)
                .padding(10.0)
                .center_y()
                .flex_wrap()
                .radius(metrics::CONTROL_RADIUS)
                .fill(p.raised)
                .border(metrics::BORDER, p.border)
                .child(icon(&icons::UPLOAD, 14.0).color(p.text_muted))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(160.0)
                        .gap(2.0)
                        .child(text(imp.name.clone()).font(ty::LABEL).color(p.text).truncate())
                        .child(
                            text(format!(
                                "{} tokens · {} · {} groups",
                                fmt_count(total_tokens(&imp.totals)),
                                fmt_cost(imp.totals.cost),
                                imp.rows.len()
                            ))
                            .font(ty::SMALL)
                            .color(p.text_muted)
                            .truncate(),
                        ),
                )
                .child(
                    Switch::new(u.overlay_imported)
                        .label("Overlay on live data")
                        .on_toggle(|s: &mut AppState| {
                            s.usage.overlay_imported ^= true;
                            s.usage.hover_bucket = None;
                        })
                        .build(&t.k)
                        .key("usage-overlay-switch"),
                )
                .child(
                    Button::new("Clear Snapshot")
                        .icon(&icons::CLOSE)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| {
                            s.usage.imported = None;
                            s.usage.hover_bucket = None;
                        })
                        .build(&t.k)
                        .key("usage-clear-snapshot"),
                ),
        );
    }

    card(t, None)
        .key("usage-tray")
        .child(
            row()
                .w_full()
                .gap(24.0)
                .flex_wrap()
                .child(export_col)
                .child(el().w(1.0).h_full().min_h(48.0).fill(p.divider).a11y_hidden())
                .child(import_col),
        )
}

/// A KPI tile: caption + optional badge, big value, then detail children.
fn kpi(t: &Theme, key: &str, caption: &str, value: String, badge_el: Option<El>, details: Vec<El>) -> El {
    let p = &t.p;
    let mut head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(text(caption.to_owned()).font(ty::CAPTION).color(p.text_muted).truncate().min_w(0.0).shrink());
    if let Some(b) = badge_el {
        head = head.child(spacer()).child(b);
    }
    col()
        .key(key.to_owned())
        .grow(1.0)
        .min_w(200.0)
        .padding(14.0)
        .gap(6.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .child(head)
        .child(text(value).font(ty::METRIC).color(p.text).nowrap())
        .children(details)
}

fn kpis(t: &Theme, data: &Shown) -> El {
    let p = &t.p;
    let c = &p.chart;
    let tot = data.totals;
    let tokens = total_tokens(tot);

    // Total tokens + mix.
    let mix = if tokens > 0 {
        format!(
            "Cache {} · Input {} · Output {}",
            fmt_pct(ratio(tot.cache_read, tokens)),
            fmt_pct(ratio(tot.input, tokens)),
            fmt_pct(ratio(tot.output, tokens))
        )
    } else {
        "No tokens in this range".to_owned()
    };
    let tokens_card = kpi(
        t,
        "usage-kpi-tokens",
        "Total tokens",
        fmt_count(tokens),
        None,
        vec![
            ratio_bar(
                vec![
                    (tot.cache_read as f64, c.cache_read),
                    (tot.input as f64, c.input),
                    (tot.output as f64, c.output),
                ],
                p.raised,
                8.0,
            )
            .key("usage-kpi-mix"),
            text(mix).font(ty::SMALL).color(p.text_faint).truncate(),
        ],
    );

    // Spend + savings.
    let hit = ratio(tot.cache_read, tot.cache_read + tot.input);
    let savings = (tot.cache_savings > 0.0).then(|| badge(t, format!("-{} saved", fmt_cost(tot.cache_savings)), Tone::Ok));
    let spend_card = kpi(
        t,
        "usage-kpi-spend",
        "Spend (est.)",
        fmt_cost(tot.cost),
        savings,
        vec![
            text(format!("Cache hit rate {}", fmt_pct(hit))).font(ty::SMALL).color(p.text_faint).truncate(),
            text(if tot.requests > 0 {
                format!("{} per request", fmt_cost(tot.cost / tot.requests as f64))
            } else {
                "—".to_owned()
            })
            .font(ty::SMALL)
            .color(p.text_faint)
            .truncate(),
        ],
    );

    // Requests + success rate.
    let success = (tot.requests > 0).then(|| ratio(tot.requests - tot.failed.min(tot.requests), tot.requests));
    let success_badge = success.map(|r| {
        let tone = if r >= 0.99 {
            Tone::Ok
        } else if r >= 0.95 {
            Tone::Warn
        } else {
            Tone::Err
        };
        badge(t, format!("{} ok", fmt_rate(r)), tone)
    });
    let requests_card = kpi(
        t,
        "usage-kpi-requests",
        "Requests",
        fmt_count(tot.requests),
        success_badge,
        vec![
            text(format!("{} failed · {} sessions", fmt_count(tot.failed), fmt_count(tot.sessions)))
                .font(ty::SMALL)
                .color(p.text_faint)
                .truncate(),
        ],
    );

    // Latency.
    let latency_card = match (tot.p50_ms, tot.p95_ms) {
        (Some(p50), p95) => kpi(
            t,
            "usage-kpi-latency",
            "Latency (P50 / P95)",
            format!("{} / {}", fmt_ms(p50), p95.map_or("—".to_owned(), fmt_ms)),
            None,
            vec![
                row()
                    .gap(12.0)
                    .child(legend_item(t, c.p50, "P50"))
                    .child(legend_item(t, c.p95, "P95")),
                text("Request-weighted across buckets").font(ty::SMALL).color(p.text_faint).truncate(),
            ],
        ),
        (None, Some(p95)) => kpi(
            t,
            "usage-kpi-latency",
            "Latency (P50 / P95)",
            format!("— / {}", fmt_ms(p95)),
            None,
            vec![text("Request-weighted across buckets").font(ty::SMALL).color(p.text_faint).truncate()],
        ),
        (None, None) => col()
            .key("usage-kpi-latency")
            .grow(1.0)
            .min_w(200.0)
            .padding(14.0)
            .gap(6.0)
            .radius(metrics::CARD_RADIUS)
            .border(metrics::BORDER, p.border)
            .border_dash(4.0, 4.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text("Latency (P50 / P95)").font(ty::CAPTION).color(p.text_muted).truncate().min_w(0.0).shrink())
                    .child(spacer())
                    .child(badge(t, "roadmap", Tone::Neutral)),
            )
            .child(text("— / —").font(ty::METRIC).color(p.text_faint).nowrap())
            .child(text("P50 / P95 · roadmap").font(ty::LABEL).color(p.text_muted).truncate())
            .child(
                text("Fills in once CLIProxyAPI reports series.latency.")
                    .font(ty::SMALL)
                    .color(p.text_faint)
                    .wrap(),
            ),
    };

    row()
        .key("usage-kpis")
        .w_full()
        .gap(metrics::GAP)
        .flex_wrap()
        .child(tokens_card)
        .child(spend_card)
        .child(requests_card)
        .child(latency_card)
}

/// Absolutely positioned axis labels, top (max) to bottom (0).
fn y_axis(t: &Theme, key: &str, labels: Vec<String>, right: bool) -> El {
    let mut axis = el().key(key.to_owned()).w(AXIS_W).h(CHART_H).a11y_hidden();
    let n = labels.len().saturating_sub(1).max(1) as f32;
    for (i, label) in labels.into_iter().enumerate() {
        let y = (CHART_H * i as f32 / n - 7.0).clamp(0.0, CHART_H - 14.0);
        let (x, w) = if right { (8.0, AXIS_W - 8.0) } else { (0.0, AXIS_W - 8.0) };
        axis = axis.child(
            text(label)
                .font(ty::MONO_SMALL)
                .color(t.p.chart.axis_text)
                .nowrap()
                .w(w)
                .align(if right { Align::Start } else { Align::End })
                .absolute(x, y),
        );
    }
    axis
}

fn axis_labels(max: f64, fmt: impl Fn(f64) -> String) -> Vec<String> {
    (0..=GRID_STEPS).map(|i| fmt(max * (GRID_STEPS - i) as f64 / GRID_STEPS as f64)).collect()
}

fn x_axis(t: &Theme, series: &[UsagePoint], sub_daily: bool) -> El {
    let mut axis = row().key("usage-x-axis").w_full().pl(AXIS_W).pr(AXIS_W).justify_between().a11y_hidden();
    let n = series.len();
    let picks: Vec<usize> = match n {
        0 => vec![],
        1 => vec![0],
        2..=4 => (0..n).collect(),
        _ => vec![0, n / 4, n / 2, 3 * n / 4, n - 1],
    };
    for i in picks {
        axis = axis.child(text(short_bucket_label(series[i].ts, sub_daily)).font(ty::MONO_SMALL).color(t.p.chart.axis_text).nowrap());
    }
    axis
}

fn chart_card(s: &AppState, t: &Theme, data: &Shown) -> El {
    let u = &s.usage;
    let p = &t.p;
    let c = &p.chart;
    let n = data.series.len();
    let selected = u.hover_bucket.filter(|i| *i < n);
    let sub_daily = is_sub_daily(data.series, u.range);

    let modes = ["Tokens & Cost", "P50 / P95 (Future)"];
    let mode_index = match u.metric {
        MetricMode::TokensCost => 0,
        MetricMode::LatencyFuture => 1,
    };
    let title = match u.metric {
        MetricMode::TokensCost => "Tokens & cost over time",
        MetricMode::LatencyFuture => "Latency percentiles",
    };
    let header = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .flex_wrap()
        .child(text(title).font(ty::TITLE).color(p.text).role("heading").level(2))
        .child(spacer())
        .child(
            SegmentedControl::new(&modes, Some(mode_index))
                .fit()
                .label("Chart metric")
                .on_pick(|s: &mut AppState, i, _: &mut Tx| {
                    s.usage.metric = if i == 0 { MetricMode::TokensCost } else { MetricMode::LatencyFuture };
                })
                .build(&t.k)
                .key("usage-metric"),
        );

    let mut legend = row().key("usage-legend").gap(14.0).flex_wrap();
    let has_latency = !data.p50.is_empty() || !data.p95.is_empty();
    match u.metric {
        MetricMode::TokensCost => {
            legend = legend
                .child(legend_item(t, c.cache_read, "Cache read"))
                .child(legend_item(t, c.input, "Input"))
                .child(legend_item(t, c.output, "Output"))
                .child(legend_item(t, c.cost, "Cost (right axis)"));
            if data.overlay.is_some() {
                legend = legend.child(legend_item(t, p.text_muted, "Imported total (dashed)"));
            }
        }
        MetricMode::LatencyFuture => {
            legend = legend.child(legend_item(t, c.p50, "P50")).child(legend_item(t, c.p95, "P95"));
            if has_latency {
                legend = legend.child(legend_item(t, c.p95.alpha(0.35), "P50–P95 band"));
            }
        }
    }

    let mut card_el = card(t, None).key("usage-chart").child(header).child(legend);

    if n == 0 && !(u.metric == MetricMode::LatencyFuture && !has_latency) {
        let (title, body) = if u.loading {
            ("Loading usage…", "Fetching token and cost history from the proxy.")
        } else if u.error.is_some() {
            ("No data", "The last refresh failed. Retry from the banner above.")
        } else if u.updated_at.is_none() && data.replaced.is_none() {
            ("Usage not loaded", "Press Refresh to load token and cost history for this range.")
        } else {
            ("No usage in this range", "Requests through the proxy appear here as stacked token bars and a cost line.")
        };
        return card_el.child(empty_state(t, title, body));
    }

    let plot = match u.metric {
        MetricMode::TokensCost => {
            let stacks: Vec<[f32; 3]> =
                data.series.iter().map(|pt| [pt.cache_read as f32, pt.input as f32, pt.output as f32]).collect();
            let overlay: Option<Vec<f32>> =
                data.overlay.map(|imp| imp.series.iter().map(|pt| point_tokens(pt) as f32).collect());
            let peak = data
                .series
                .iter()
                .map(point_tokens)
                .chain(data.overlay.iter().flat_map(|imp| imp.series.iter().map(point_tokens)))
                .max()
                .unwrap_or(0);
            let max_tokens = nice_ceil(peak as f64);
            let max_cost_raw = data.series.iter().map(|pt| pt.cost).fold(0.0, f64::max);
            let max_cost = if max_cost_raw > 0.0 { nice_ceil(max_cost_raw / 0.92) } else { 0.0 };
            let chart = TokenChart {
                stacks,
                costs: data.series.iter().map(|pt| pt.cost as f32).collect(),
                overlay,
                max_tokens: max_tokens as f32,
                max_cost: max_cost as f32,
                selected,
                colors: [c.cache_read, c.input, c.output],
                cost: c.cost,
                overlay_color: p.text_muted,
                grid: c.grid,
                highlight: p.hover,
            };
            let cost_axis = if max_cost > 0.0 {
                // The top tick is `max_cost`, the same value the cost line is scaled against.
                axis_labels(max_cost, fmt_cost)
            } else {
                vec![String::new(); GRID_STEPS + 1]
            };
            row()
                .w_full()
                .child(y_axis(t, "usage-y-tokens", axis_labels(max_tokens, |v| fmt_count(v.round() as u64)), false))
                .child(chart_canvas(n, move |[w, h], _| chart.draw(w, h)))
                .child(y_axis(t, "usage-y-cost", cost_axis, true))
        }
        MetricMode::LatencyFuture if has_latency => {
            let to32 = |v: &[f64]| -> Vec<f32> { v.iter().map(|x| if x.is_finite() { x.max(0.0) as f32 } else { 0.0 }).collect() };
            let peak = data.p95.iter().chain(data.p50).copied().filter(|v| v.is_finite()).fold(0.0, f64::max);
            let max = nice_ceil(peak / 0.92);
            let chart = LatencyChart {
                p50: to32(data.p50),
                p95: to32(data.p95),
                max: max as f32,
                selected,
                p50_color: c.p50,
                p95_color: c.p95,
                grid: c.grid,
                highlight: p.hover,
            };
            let labels = axis_labels(max, fmt_ms);
            row()
                .w_full()
                .child(y_axis(t, "usage-y-latency", labels, false))
                .child(chart_canvas(n.max(chart.p50.len()), move |[w, h], _| chart.draw(w, h)))
                .child(el().w(AXIS_W).h(CHART_H))
        }
        MetricMode::LatencyFuture => {
            let (p50c, p95c, gridc) = (c.p50, c.p95, c.grid);
            let ghost = canvas_with(move |[w, h], _| ghost_latency(w, h, p50c, p95c, gridc))
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .a11y_hidden();
            let note = col()
                .key("usage-latency-placeholder")
                .max_w(460.0)
                .padding(16.0)
                .gap(6.0)
                .items_center()
                .radius(metrics::CARD_RADIUS)
                .fill(p.surface.alpha(0.92))
                .border(metrics::BORDER, p.border)
                .child(badge(t, "roadmap", Tone::Neutral))
                .child(text("Latency percentiles are wired up").font(ty::TITLE).color(p.text))
                .child(
                    text(
                        "This chart draws P50 / P95 lines and a band as soon as CLIProxyAPI emits \
                         series.latency (p50_ms / p95_ms per bucket) in usage history. No UI change needed.",
                    )
                    .font(ty::SMALL)
                    .color(p.text_muted)
                    .wrap()
                    .align(Align::Center),
                );
            return card_el.child(
                el().key("usage-latency-preview")
                    .w_full()
                    .h(CHART_H)
                    .center()
                    .child(ghost)
                    .child(note),
            );
        }
    };

    card_el = card_el.child(plot).child(x_axis(t, data.series, sub_daily));
    card_el.child(bucket_strip(s, t, data, selected, sub_daily))
}

/// The interactive plot surface: hovering picks the bucket under the pointer (sticky, so the
/// strip below stays readable while the pointer moves to its controls).
fn chart_canvas(n: usize, draw: impl Fn([f32; 2], f32) -> Shape + 'static) -> El {
    canvas_with(draw)
        .key("usage-plot")
        .grow(1.0)
        .min_w(0.0)
        .h(CHART_H)
        .label("Usage chart. Hover to inspect a time bucket; details are listed below the chart.")
        .on_pointer_move_local(move |s: &mut AppState, e: rune::PointerEvent, _: &mut Tx| {
            if n == 0 || e.w <= 0.0 {
                return;
            }
            let i = ((e.x / e.w) * n as f32).floor().clamp(0.0, (n - 1) as f32) as usize;
            if s.usage.hover_bucket != Some(i) {
                s.usage.hover_bucket = Some(i);
            }
        })
}

fn strip_cell(t: &Theme, label: &str, value: String, swatch: Option<Color>) -> El {
    let p = &t.p;
    let mut head = row().gap(5.0).center_y();
    if let Some(color) = swatch {
        head = head.child(el().size(7.0, 7.0).radius(2.0).fill(color).a11y_hidden());
    }
    head = head.child(text(label.to_owned()).font(ty::CAPTION).color(p.text_muted).nowrap());
    col().gap(2.0).min_w(72.0).child(head).child(text(value).font(ty::NUM).color(p.text).nowrap())
}

fn bucket_strip(s: &AppState, t: &Theme, data: &Shown, selected: Option<usize>, sub_daily: bool) -> El {
    let p = &t.p;
    let c = &p.chart;
    let n = data.series.len();
    let i = selected.unwrap_or(n.saturating_sub(1));
    let Some(pt) = data.series.get(i) else {
        return el();
    };
    let is_latest = selected.is_none() || i + 1 == n;
    let caption = if selected.is_none() { "Latest bucket".to_owned() } else { format!("Bucket {} of {n}", i + 1) };

    let nav = row()
        .gap(4.0)
        .center_y()
        .child(
            IconButton::new(&CHEVRON_LEFT)
                .label("Previous bucket")
                .disabled(i == 0)
                .on_press(move |s: &mut AppState| s.usage.hover_bucket = Some(i.saturating_sub(1)))
                .build(&t.k)
                .key("usage-bucket-prev"),
        )
        .child(
            IconButton::new(&CHEVRON_RIGHT)
                .label("Next bucket")
                .disabled(i + 1 >= n)
                .on_press(move |s: &mut AppState| s.usage.hover_bucket = Some((i + 1).min(n.saturating_sub(1))))
                .build(&t.k)
                .key("usage-bucket-next"),
        )
        .child(
            Button::new("Latest")
                .variant(ButtonVariant::GhostMuted)
                .disabled(is_latest && selected.is_none())
                .on_press(|s: &mut AppState| s.usage.hover_bucket = None)
                .build(&t.k)
                .key("usage-bucket-latest"),
        );

    let mut cells = row()
        .key("usage-bucket-cells")
        .grow(1.0)
        .min_w(0.0)
        .gap(18.0)
        .flex_wrap()
        .child(
            col()
                .gap(2.0)
                .min_w(120.0)
                .child(text(caption).font(ty::CAPTION).color(p.text_muted).nowrap())
                .child(text(bucket_label(pt.ts, sub_daily)).font(ty::BODY_MEDIUM).color(p.text).nowrap()),
        )
        .child(strip_cell(t, "Cache read", fmt_count(pt.cache_read), Some(c.cache_read)))
        .child(strip_cell(t, "Input", fmt_count(pt.input), Some(c.input)))
        .child(strip_cell(t, "Output", fmt_count(pt.output), Some(c.output)))
        .child(strip_cell(t, "Total", fmt_count(point_tokens(pt)), None))
        .child(strip_cell(t, "Requests", fmt_count(pt.requests), None))
        .child(strip_cell(t, "Cost", fmt_cost(pt.cost), Some(c.cost)));
    if let (Some(p50), Some(p95)) = (data.p50.get(i), data.p95.get(i)) {
        cells = cells.child(strip_cell(t, "P50 / P95", format!("{} / {}", fmt_ms(*p50), fmt_ms(*p95)), Some(c.p95)));
    }
    if let Some(imp) = data.overlay {
        let value = imp.series.get(i).map_or("—".to_owned(), |ip| fmt_count(point_tokens(ip)));
        cells = cells.child(strip_cell(t, "Imported total", value, Some(p.text_muted)));
    }
    let _ = s;

    row()
        .key("usage-bucket-strip")
        .w_full()
        .gap(12.0)
        .padding(10.0)
        .center_y()
        .radius(metrics::CONTROL_RADIUS)
        .fill(p.raised)
        .border(metrics::BORDER, p.border)
        .child(cells)
        .child(nav)
}

/// Column widths of the breakdown table.
const COL_MODEL: f32 = 190.0;
const COL_SHARE: f32 = 150.0;
const COL_NUM: f32 = 84.0;

fn breakdown(s: &AppState, t: &Theme, data: &Shown) -> El {
    let u = &s.usage;
    let p = &t.p;
    let group_label = u.group_by.label();
    let header = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(text(format!("By {}", group_label.to_lowercase())).font(ty::TITLE).color(p.text).role("heading").level(2))
        .child(spacer())
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&icons::TRAFFIC, 13.0).color(p.text_faint))
                .child(text("Select a row to open its requests in Traffic & Logs").font(ty::SMALL).color(p.text_faint).truncate()),
        );

    let mut table = card(t, None).key("usage-breakdown").child(header);
    if data.rows.is_empty() {
        let (title, body) = if u.loading {
            ("Loading…", "Breakdown rows appear when usage history arrives.")
        } else {
            ("No usage yet", "Each group gets a row here; selecting one cross-filters Traffic & Logs.")
        };
        return table.child(empty_state(t, title, body));
    }

    let cap = |label: &str, w: Option<f32>, end: bool| {
        let mut x = text(label.to_owned()).font(ty::CAPTION).color(p.text_muted).nowrap();
        x = match w {
            Some(w) => x.w(w),
            None => x.grow(1.0).min_w(0.0),
        };
        if end { x.align(Align::End) } else { x }
    };
    table = table.child(
        row()
            .key("usage-breakdown-head")
            .w_full()
            .px(10.0)
            .pb(6.0)
            .gap(12.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
            .child(cap(group_label, None, false))
            .child(cap("Top model", Some(COL_MODEL), false))
            .child(cap("Share", Some(COL_SHARE), false))
            .child(cap("Requests", Some(COL_NUM), true))
            .child(cap("Tokens", Some(COL_NUM), true))
            .child(cap("Est. cost", Some(COL_NUM), true)),
    );

    let sum: u64 = data.rows.iter().map(row_tokens).sum();
    let group_by = u.group_by;
    let mut body = col().key("usage-breakdown-rows").w_full();
    for (i, r) in data.rows.iter().enumerate() {
        let share = ratio(row_tokens(r), sum);
        let color = p.chart.series[i % p.chart.series.len()];
        let key = r.key.clone();
        let label = format!("Show {} {} in Traffic & Logs", group_label.to_lowercase(), r.label);
        let num = |v: String| text(v).font(ty::NUM).color(p.text).nowrap().w(COL_NUM).align(Align::End);
        body = body.child(
            row()
                .key(format!("usage-row-{i}"))
                .role("button")
                .label(label)
                .focusable(true)
                .w_full()
                .h(38.0)
                .px(10.0)
                .gap(12.0)
                .center_y()
                .radius(6.0)
                .hover(p.hover)
                .press(p.press)
                .on_press(move |s: &mut AppState| {
                    s.show_traffic_for(group_by, key.clone());
                    // Traffic may never have been opened: make sure it loads.
                    crate::shell::ensure_route_loaded(s);
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(8.0)
                        .center_y()
                        .child(el().size(8.0, 8.0).radius(2.0).fill(color).a11y_hidden())
                        .child(text(r.label.clone()).font(ty::BODY_MEDIUM).color(p.text).truncate().min_w(0.0).shrink()),
                )
                .child(
                    text(r.top_model.clone().unwrap_or_else(|| "—".to_owned()))
                        .font(ty::MONO_SMALL)
                        .color(if r.top_model.is_some() { p.text_muted } else { p.text_faint })
                        .truncate()
                        .w(COL_MODEL),
                )
                .child(
                    row()
                        .w(COL_SHARE)
                        .gap(8.0)
                        .center_y()
                        .child(row().grow(1.0).min_w(0.0).child(ratio_bar(vec![(share, color)], p.raised, 6.0)))
                        .child(text(fmt_pct(share)).font(ty::NUM).color(p.text_muted).nowrap().w(38.0).align(Align::End)),
                )
                .child(num(fmt_count(r.requests)))
                .child(num(fmt_count(row_tokens(r))))
                .child(num(fmt_cost(r.cost))),
        );
    }
    table.child(body)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::state::ConnStatus;

    fn summary() -> UsageSummary {
        let totals = |tokens: f64, requests: f64, cost: f64| ApiTotals {
            tokens,
            uncached_input: tokens * 0.3,
            cache_read: tokens * 0.5,
            cache_write: tokens * 0.05,
            output: tokens * 0.15,
            requests,
            failed: 1.0,
            sessions: 2.0,
            cost,
            cache_savings: cost * 0.4,
            ..ApiTotals::default()
        };
        UsageSummary {
            from: 1_700_000_000_000,
            to: 1_700_007_200_000,
            group_by: UsageGroupBy::Client,
            bucket: UsageBucket::Hour,
            totals: totals(3000.0, 30.0, 1.5),
            groups: vec![
                UsageGroupSummary {
                    key: "small".into(),
                    totals: totals(1000.0, 10.0, 0.5),
                    share: 1.0 / 3.0,
                    models: vec![],
                },
                UsageGroupSummary {
                    key: "big".into(),
                    totals: totals(2000.0, 20.0, 1.0),
                    share: 2.0 / 3.0,
                    models: vec![
                        UsageModelSummary { model: "gpt-x".into(), tokens: 500.0, ..Default::default() },
                        UsageModelSummary { model: "claude-y".into(), tokens: 1500.0, ..Default::default() },
                    ],
                },
            ],
            series: UsageSeries {
                buckets: vec![1_700_000_000_000, 1_700_003_600_000],
                groups: BTreeMap::from([
                    ("big".into(), vec![1200.0, 800.0]),
                    ("small".into(), vec![400.0, 600.0]),
                ]),
                cost: BTreeMap::from([("big".into(), vec![0.6, 0.4]), ("small".into(), vec![0.2, 0.3])]),
                types: UsageTypeSeries {
                    input: vec![400.0, 500.0],
                    cache_read: vec![800.0, 700.0],
                    cache_write: vec![100.0, 50.0],
                    output: vec![300.0, 150.0],
                },
                requests: vec![10.0, 20.0],
                latency: Some(UsageLatencySeries { p50_ms: vec![100.0, 200.0], p95_ms: vec![400.0, 700.0] }),
            },
        }
    }

    fn connected_state() -> AppState {
        let mut s = AppState::default();
        s.session.status = ConnStatus::Connected;
        s
    }

    #[test]
    fn usage_maps_summary_into_ui_state() {
        let sum = summary();
        let pts = points_from_summary(&sum);
        assert_eq!(pts.len(), 2);
        assert_eq!(pts[0].ts, 1_700_000_000);
        assert_eq!(pts[0].input, 500, "cache writes fold into input");
        assert_eq!(pts[0].cache_read, 800);
        assert!((pts[1].cost - 0.7).abs() < 1e-9, "cost sums across groups");

        let rows = rows_from_summary(&sum);
        assert_eq!(rows[0].key, "big", "rows sort by tokens");
        assert_eq!(rows[0].top_model.as_deref(), Some("claude-y"));
        assert_eq!(rows[1].top_model, None);

        let totals = totals_from_summary(&sum);
        assert_eq!(totals.requests, 30);
        assert_eq!(totals.input, 1050);
        // Request-weighted: (100*10 + 200*20) / 30.
        assert!((totals.p50_ms.unwrap() - 5000.0 / 30.0).abs() < 1e-9);
    }

    #[test]
    fn usage_finish_drops_stale_and_superseded_answers() {
        let mut s = connected_state();
        let rev = s.session.revision;
        s.usage.loading = true;
        let ok = || Ok(UsageHistoryResult { enabled: true, summary: Some(summary()) });

        let (range, group) = (s.usage.range, s.usage.group_by);
        s.usage.request_id = 7;
        let id = s.usage.request_id;

        // Superseded by a newer request for the same range and grouping (ABA): dropped.
        assert!(!finish_usage(&mut s, rev, id - 1, range, group, ok()));
        assert!(s.usage.loading && s.usage.series.is_empty());

        // Session changed: dropped.
        assert!(!finish_usage(&mut s, rev.wrapping_add(1), id, range, group, ok()));
        assert!(s.usage.loading && s.usage.series.is_empty());

        // Range moved on: dropped.
        assert!(!finish_usage(&mut s, rev, id, UsageRange::D90, group, ok()));
        assert!(s.usage.series.is_empty());

        // Stale connection error: silent.
        assert!(finish_usage(&mut s, rev, id, range, group, Err(ApiError::StaleConnection)));
        assert!(!s.usage.loading && s.usage.error.is_none());

        // Current answer lands.
        assert!(finish_usage(&mut s, rev, id, range, group, ok()));
        assert_eq!(s.usage.series.len(), 2);
        assert_eq!(s.usage.rows.len(), 2);
        assert_eq!(s.usage.series_p95_ms, vec![400.0, 700.0]);
        assert!(s.usage.updated_at.is_some());
        // The lossless summary is what exports use.
        assert_eq!(export_summary(&s), summary());

        // Disabled backend: clear data, explain.
        assert!(finish_usage(&mut s, rev, id, range, group, Ok(UsageHistoryResult { enabled: false, summary: None })));
        assert!(s.usage.series.is_empty());
        assert_eq!(s.usage.error.as_deref(), Some(USAGE_DISABLED));
    }

    #[test]
    fn usage_snapshot_round_trips_through_export_and_import() {
        let mut s = connected_state();
        apply_summary(&mut s.usage, &summary());
        // No cached live summary: rebuilt from UI state, and it must pass import validation.
        let rebuilt = summary_from_parts(
            s.usage.group_by,
            &s.usage.series,
            &s.usage.rows,
            &s.usage.totals,
            &s.usage.series_p50_ms,
            &s.usage.series_p95_ms,
        );
        let json = bundle::export_usage_json(&rebuilt).expect("export");
        s.usage.import_input = TextEdit::new(json);
        import_snapshot(&mut s);
        let imp = s.usage.imported.as_ref().expect("imported");
        assert_eq!(imp.series, s.usage.series);
        assert_eq!(imp.totals.requests, 30);
        assert_eq!(imp.rows.len(), 2);
        assert!(s.usage.import_input.text.is_empty(), "input clears after import");

        // Garbage is rejected with a toast, not a panic.
        s.usage.import_input = TextEdit::new("{ nope");
        let toasts = s.toasts.len();
        import_snapshot(&mut s);
        assert!(s.toasts.len() > toasts || s.toasts.len() == 4);
        assert_eq!(s.toasts.last().map(|t| t.tone), Some(Tone::Err));
    }

    #[test]
    fn usage_replace_mode_shows_the_snapshot() {
        let mut s = connected_state();
        apply_summary(&mut s.usage, &summary());
        let mut other = summary();
        other.totals.requests = 99.0;
        let imported = ImportedUsageSnapshot {
            exported_at: "2026-11-28T10:00:00.000Z".into(),
            exported_at_ms: 0,
            generator: "test".into(),
            metadata: bundle::import_usage_json(&bundle::export_usage_json(&other).unwrap()).unwrap().metadata,
            summary: other,
        };
        s.usage.imported = Some(snapshot_from_import(&imported, 0));
        s.usage.overlay_imported = true;
        assert_eq!(shown(&s.usage).totals.requests, 30);
        assert!(shown(&s.usage).overlay.is_some());
        s.usage.overlay_imported = false;
        assert_eq!(shown(&s.usage).totals.requests, 99);
        assert!(shown(&s.usage).replaced.is_some());
        assert_eq!(export_summary(&s).totals.requests, 99.0);
    }

    #[test]
    fn usage_snapshot_name_survives_multibyte_exported_at() {
        // 15 ASCII bytes then a 3-byte char straddling byte 16: byte slicing would panic.
        let imported = ImportedUsageSnapshot {
            exported_at: "2026-11-28T10:0€€€ — ünïcødé".into(),
            exported_at_ms: 0,
            generator: "test".into(),
            metadata: bundle::import_usage_json(&bundle::export_usage_json(&summary()).unwrap())
                .unwrap()
                .metadata,
            summary: summary(),
        };
        let snap = snapshot_from_import(&imported, 0);
        assert!(snap.name.contains("exported 2026-11-28 10:0€"), "{}", snap.name);

        let mut empty = imported.clone();
        empty.exported_at = String::new();
        assert!(snapshot_from_import(&empty, 0).name.ends_with("unknown date"));

        let mut short = imported;
        short.exported_at = "日本".into();
        assert!(snapshot_from_import(&short, 0).name.ends_with("exported 日本"));
    }

    #[test]
    fn usage_sub_daily_buckets_are_classified_by_step() {
        let pts = |step: i64| vec![UsagePoint { ts: 0, ..Default::default() }, UsagePoint { ts: step, ..Default::default() }];
        assert!(is_sub_daily(&pts(3600), UsageRange::D7));
        assert!(is_sub_daily(&pts(7200), UsageRange::D7), "2 h buckets are sub-daily");
        assert!(is_sub_daily(&pts(21_600), UsageRange::D30));
        assert!(!is_sub_daily(&pts(86_400), UsageRange::H24));
        assert!(is_sub_daily(&[], UsageRange::H24));
        assert!(!is_sub_daily(&[], UsageRange::D7));
        assert_eq!(step_label(3600), "hourly");
        assert_eq!(step_label(7200), "2h");
        assert_eq!(step_label(900), "15-min");
        assert_eq!(step_label(86_400), "daily");
        assert_eq!(step_label(7 * 86_400), "7-day");
        // Exports of 2 h data keep the sub-daily bucket kind.
        let sum = summary_from_parts(GroupBy::Model, &pts(7200), &[], &UsageTotals::default(), &[], &[]);
        assert_eq!(sum.bucket, UsageBucket::Hour);
    }

    #[test]
    fn usage_formatting_helpers() {
        assert_eq!(nice_ceil(0.0), 1.0);
        assert_eq!(nice_ceil(7.0), 10.0);
        assert_eq!(nice_ceil(180.0), 200.0);
        assert_eq!(nice_ceil(2400.0), 2500.0);
        assert_eq!(fmt_pct(0.004), "<1%");
        assert_eq!(fmt_pct(0.62), "62%");
        assert_eq!(fmt_ms(320.0), "320 ms");
        assert_eq!(fmt_ms(1240.0), "1.24 s");
        assert_eq!(range_days(UsageRange::H24), 1);
        assert_eq!(range_days(UsageRange::D90), 90);
        for g in GroupBy::ALL {
            assert_eq!(ui_group_by(api_group_by(g)), g);
        }
    }

    #[test]
    fn usage_view_renders_and_rows_cross_filter_to_traffic() {
        use rune::Env;
        let mut rt = crate::app().headless_runtime(crate::WINDOW_SIZE, Env { system_dark: true, scale: 1.0 });
        rt.update(|s, _| {
            s.handle = None; // hermetic: no network
            s.session.status = ConnStatus::Connected;
            s.route = Route::Usage;
            apply_summary(&mut s.usage, &summary());
            s.usage.updated_at = Some(1_700_000_000);
        });
        rt.frame(0.0);
        for key in ["usage-kpis", "usage-kpi-tokens", "usage-kpi-latency", "usage-plot", "usage-bucket-strip", "usage-row-0"] {
            assert!(rt.find(key).is_some(), "{key} renders");
        }

        // Tray toggles.
        let (x, y) = rt.find("usage-tray-toggle").expect("tray toggle");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.usage.tray_open);
        assert!(rt.find("usage-tray").is_some());

        // Latency mode renders the real chart since the fixture has series.latency.
        rt.update(|s, _| s.usage.metric = MetricMode::LatencyFuture);
        rt.frame(0.0);
        assert!(rt.find("usage-plot").is_some());
        rt.update(|s, _| {
            s.usage.series_p50_ms.clear();
            s.usage.series_p95_ms.clear();
        });
        rt.frame(0.0);
        assert!(rt.find("usage-latency-placeholder").is_some());
        rt.update(|s, _| {
            s.usage.metric = MetricMode::TokensCost;
            s.usage.tray_open = false;
        });
        rt.frame(0.0);

        // Row press → Traffic with a cross-filter.
        let (x, y) = rt.find("usage-row-0").expect("first row");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.route, Route::Traffic);
        let filter = rt.state.traffic.cross_filter.clone().expect("cross filter");
        assert_eq!(filter.dimension, GroupBy::Client);
        assert_eq!(filter.value, "big");
    }
}
