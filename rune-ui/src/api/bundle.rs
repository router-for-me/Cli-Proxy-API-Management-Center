//! Export and import: telemetry snapshots (CSV and versioned JSON) and workspace bundles
//! (config + routing + providers) with secret redaction and a dry-run import diff.
//!
//! Nothing here writes to the backend. An import produces a preview; applying it is a separate,
//! explicit step through the config/provider APIs.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::providers::providers_from_config;
use super::routing::read_routing_settings;
use super::types::{
    ConfigDocument, ProviderEntry, RoutingSettings, UsageGroupBy, UsageGroupSummary, UsageSummary,
    UsageTotals,
};

pub const USAGE_SNAPSHOT_FORMAT: &str = "cpamc_usage_snapshot_v1";
pub const WORKSPACE_BUNDLE_FORMAT: &str = "cpamc_workspace_bundle_v1";
pub const BUNDLE_VERSION: u64 = 1;
pub const GENERATOR: &str = "cpamc-rune-ui";
/// Replaces every secret in a redacted bundle. Importers must never write it back.
pub const REDACTED_PLACEHOLDER: &str = "__CPAMC_REDACTED__";

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BundleError {
    #[error("invalid JSON: {0}")]
    Json(String),
    #[error("unsupported format {found:?}; expected {expected:?}")]
    UnsupportedFormat {
        expected: &'static str,
        found: String,
    },
    #[error("unsupported version {0}")]
    UnsupportedVersion(u64),
    #[error("invalid CSV: {0}")]
    Csv(String),
    #[error("invalid snapshot: {}", .0.join("; "))]
    Invalid(Vec<String>),
}

fn rfc3339(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

fn parse_envelope(raw: &str, expected: &'static str) -> Result<Map<String, Value>, BundleError> {
    let value: Value = serde_json::from_str(raw).map_err(|e| BundleError::Json(e.to_string()))?;
    let Value::Object(map) = value else {
        return Err(BundleError::Invalid(vec![
            "top level must be an object".into(),
        ]));
    };
    let found = map
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if found != expected {
        return Err(BundleError::UnsupportedFormat {
            expected,
            found: found.to_string(),
        });
    }
    match map.get("version").and_then(Value::as_u64) {
        Some(BUNDLE_VERSION) => Ok(map),
        Some(other) => Err(BundleError::UnsupportedVersion(other)),
        None => Err(BundleError::Invalid(vec!["missing version".into()])),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* CSV                                                                                          */
/* ------------------------------------------------------------------------------------------ */

/// RFC 4180 field quoting.
pub fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) || value.starts_with(' ') || value.ends_with(' ') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Characters that make spreadsheet apps evaluate a cell as a formula (CSV/formula injection).
const FORMULA_TRIGGERS: [char; 6] = ['=', '+', '-', '@', '\t', '\r'];

/// Neutralize an untrusted text cell: a leading formula trigger gets a `'` prefix, which
/// spreadsheets treat as "literal text" and hide. A leading `'` is doubled so the escape is
/// reversible; [`csv_text_unescape`] undoes exactly one level. Numeric columns never use this.
pub fn csv_text_escape(value: &str) -> String {
    if value.starts_with(FORMULA_TRIGGERS) || value.starts_with('\'') {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

/// Inverse of [`csv_text_escape`].
pub fn csv_text_unescape(value: &str) -> String {
    value.strip_prefix('\'').unwrap_or(value).to_string()
}

fn csv_row(fields: &[String]) -> String {
    fields
        .iter()
        .map(|f| csv_field(f))
        .collect::<Vec<_>>()
        .join(",")
}

/// RFC 4180 parser (quoted fields, doubled quotes, CRLF or LF). Blank trailing lines dropped.
pub fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, BundleError> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;
    // A quoted field just closed: only a separator, a line end or EOF may follow.
    let mut quote_closed = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => {
                    in_quotes = false;
                    quote_closed = true;
                }
                other => field.push(other),
            }
            continue;
        }
        if quote_closed && !matches!(c, ',' | '\n' | '\r') {
            return Err(BundleError::Csv(
                "unexpected text after a closing quote".into(),
            ));
        }
        quote_closed = false;
        match c {
            '"' if !field_started => {
                in_quotes = true;
                field_started = true;
            }
            '"' => {
                return Err(BundleError::Csv(
                    "unexpected quote inside an unquoted field".into(),
                ));
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                field_started = false;
            }
            other => {
                field.push(other);
                field_started = true;
            }
        }
    }
    if in_quotes {
        return Err(BundleError::Csv("unterminated quoted field".into()));
    }
    if field_started || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    while rows.last().is_some_and(|r| r.len() == 1 && r[0].is_empty()) {
        rows.pop();
    }
    Ok(rows)
}

const USAGE_CSV_HEADER: [&str; 16] = [
    "row_type",
    "group_by",
    "key",
    "tokens",
    "uncached_input",
    "cache_read",
    "cache_write",
    "output",
    "reasoning",
    "requests",
    "failed",
    "sessions",
    "cost",
    "cache_savings",
    "unpriced_tokens",
    "share",
];

fn totals_fields(t: &UsageTotals) -> [f64; 12] {
    [
        t.tokens,
        t.uncached_input,
        t.cache_read,
        t.cache_write,
        t.output,
        t.reasoning,
        t.requests,
        t.failed,
        t.sessions,
        t.cost,
        t.cache_savings,
        t.unpriced_tokens,
    ]
}

fn totals_from(values: &[f64]) -> UsageTotals {
    UsageTotals {
        tokens: values[0],
        uncached_input: values[1],
        cache_read: values[2],
        cache_write: values[3],
        output: values[4],
        reasoning: values[5],
        requests: values[6],
        failed: values[7],
        sessions: values[8],
        cost: values[9],
        cache_savings: values[10],
        unpriced_tokens: values[11],
    }
}

/// One row per group plus a `total` row. Lossless for group totals and share; use the JSON
/// snapshot for per-model detail and series.
pub fn export_usage_csv(summary: &UsageSummary) -> String {
    let mut out = csv_row(&USAGE_CSV_HEADER.map(str::to_string)) + "\r\n";
    let group_by = summary.group_by.as_str().to_string();
    for group in &summary.groups {
        let mut fields = vec![
            "group".to_string(),
            group_by.clone(),
            csv_text_escape(&group.key),
        ];
        fields.extend(totals_fields(&group.totals).iter().map(f64::to_string));
        fields.push(group.share.to_string());
        out += &(csv_row(&fields) + "\r\n");
    }
    let mut fields = vec!["total".to_string(), group_by, String::new()];
    fields.extend(totals_fields(&summary.totals).iter().map(f64::to_string));
    fields.push("1".into());
    out += &(csv_row(&fields) + "\r\n");
    out
}

/// Long-format series: one row per bucket and group.
pub fn export_usage_series_csv(summary: &UsageSummary) -> String {
    let mut out = String::from("bucket_start_ms,bucket_start_utc,group,tokens,cost\r\n");
    for (i, bucket) in summary.series.buckets.iter().enumerate() {
        for (group, tokens) in &summary.series.groups {
            let cost = summary
                .series
                .cost
                .get(group)
                .and_then(|c| c.get(i))
                .copied()
                .unwrap_or(0.0);
            let fields = [
                bucket.to_string(),
                rfc3339(*bucket),
                csv_text_escape(group),
                tokens.get(i).copied().unwrap_or(0.0).to_string(),
                cost.to_string(),
            ];
            out += &(csv_row(&fields) + "\r\n");
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageCsvImport {
    pub group_by: UsageGroupBy,
    pub totals: Option<UsageTotals>,
    /// Groups without per-model detail (CSV does not carry it).
    pub groups: Vec<UsageGroupSummary>,
}

fn parse_metric(value: &str, row: usize, column: &str) -> Result<f64, String> {
    let v: f64 = value
        .trim()
        .parse()
        .map_err(|_| format!("row {row}: {column} is not a number"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "row {row}: {column} must be a finite, non-negative number"
        ));
    }
    Ok(v)
}

/// Strictly parse [`export_usage_csv`] output.
pub fn import_usage_csv(text: &str) -> Result<UsageCsvImport, BundleError> {
    let rows = parse_csv(text.trim_start_matches('\u{feff}'))?;
    let (header, body) = rows
        .split_first()
        .ok_or_else(|| BundleError::Csv("empty file".into()))?;
    if header.iter().map(String::as_str).ne(USAGE_CSV_HEADER) {
        return Err(BundleError::Csv("unexpected header".into()));
    }
    let mut errors = Vec::new();
    let mut group_by: Option<String> = None;
    let mut totals = None;
    let mut groups = Vec::new();
    let mut keys = BTreeSet::new();
    for (index, row) in body.iter().enumerate() {
        let n = index + 2;
        if row.len() != USAGE_CSV_HEADER.len() {
            errors.push(format!(
                "row {n}: expected {} fields, found {}",
                USAGE_CSV_HEADER.len(),
                row.len()
            ));
            continue;
        }
        if !UsageGroupBy::ALL.iter().any(|g| g.as_str() == row[1]) {
            errors.push(format!("row {n}: unknown group_by {:?}", row[1]));
        }
        match &group_by {
            None => group_by = Some(row[1].clone()),
            Some(g) if *g != row[1] => errors.push(format!("row {n}: mixed group_by values")),
            _ => {}
        }
        let mut values = Vec::with_capacity(13);
        for (column, value) in USAGE_CSV_HEADER[3..].iter().zip(&row[3..]) {
            match parse_metric(value, n, column) {
                Ok(v) => values.push(v),
                Err(e) => errors.push(e),
            }
        }
        if values.len() != 13 {
            continue;
        }
        match row[0].as_str() {
            "group" => {
                let key = csv_text_unescape(&row[2]);
                if key.is_empty() || !keys.insert(key.clone()) {
                    errors.push(format!("row {n}: empty or duplicate group key"));
                }
                groups.push(UsageGroupSummary {
                    key,
                    totals: totals_from(&values[..12]),
                    share: values[12],
                    models: Vec::new(),
                });
            }
            "total" if totals.is_none() => totals = Some(totals_from(&values[..12])),
            "total" => errors.push(format!("row {n}: duplicate total row")),
            other => errors.push(format!("row {n}: unknown row_type {other:?}")),
        }
    }
    if !errors.is_empty() {
        return Err(BundleError::Invalid(errors));
    }
    Ok(UsageCsvImport {
        group_by: UsageGroupBy::parse(group_by.as_deref().unwrap_or_default()),
        totals,
        groups,
    })
}

/* ------------------------------------------------------------------------------------------ */
/* Usage JSON snapshot                                                                          */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshotMetadata {
    pub group_by: UsageGroupBy,
    pub bucket: super::types::UsageBucket,
    pub from: i64,
    pub to: i64,
    pub bucket_count: usize,
    pub group_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedUsageSnapshot {
    pub exported_at: String,
    pub exported_at_ms: i64,
    pub generator: String,
    pub metadata: UsageSnapshotMetadata,
    pub summary: UsageSummary,
}

fn usage_metadata(summary: &UsageSummary) -> UsageSnapshotMetadata {
    UsageSnapshotMetadata {
        group_by: summary.group_by,
        bucket: summary.bucket,
        from: summary.from,
        to: summary.to,
        bucket_count: summary.series.buckets.len(),
        group_count: summary.groups.len(),
    }
}

pub fn export_usage_json(summary: &UsageSummary) -> Result<String, BundleError> {
    export_usage_json_at(summary, super::http::now_ms())
}

/// Versioned envelope; deterministic for a given `exported_at_ms`.
pub fn export_usage_json_at(
    summary: &UsageSummary,
    exported_at_ms: i64,
) -> Result<String, BundleError> {
    let envelope = json!({
        "format": USAGE_SNAPSHOT_FORMAT,
        "version": BUNDLE_VERSION,
        "generator": GENERATOR,
        "exported_at": rfc3339(exported_at_ms),
        "exported_at_ms": exported_at_ms,
        "metadata": usage_metadata(summary),
        "summary": summary,
    });
    serde_json::to_string_pretty(&envelope).map_err(|e| BundleError::Json(e.to_string()))
}

fn check_series(errors: &mut Vec<String>, name: &str, values: &[f64], length: usize) {
    if values.len() != length {
        errors.push(format!(
            "series.{name} has {} values for {length} buckets",
            values.len()
        ));
    }
    if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
        errors.push(format!(
            "series.{name} contains a negative or non-finite value"
        ));
    }
}

fn check_totals(errors: &mut Vec<String>, name: &str, totals: &UsageTotals) {
    if totals_fields(totals)
        .iter()
        .any(|v| !v.is_finite() || *v < 0.0)
    {
        errors.push(format!("{name} contains a negative or non-finite value"));
    }
    if totals.failed > totals.requests {
        errors.push(format!("{name}: failed exceeds requests"));
    }
}

/// Structural checks shared by import and tests.
pub fn validate_usage_summary(summary: &UsageSummary) -> Vec<String> {
    let mut errors = Vec::new();
    if summary.from > summary.to {
        errors.push("from is after to".into());
    }
    let s = &summary.series;
    let n = s.buckets.len();
    if s.buckets.windows(2).any(|w| w[0] >= w[1]) {
        errors.push("series.buckets must be strictly increasing".into());
    }
    for (name, values) in [
        ("requests", &s.requests),
        ("types.input", &s.types.input),
        ("types.cache_read", &s.types.cache_read),
        ("types.cache_write", &s.types.cache_write),
        ("types.output", &s.types.output),
    ] {
        check_series(&mut errors, name, values, n);
    }
    for (group, values) in &s.groups {
        check_series(&mut errors, &format!("groups[{group}]"), values, n);
    }
    for (group, values) in &s.cost {
        check_series(&mut errors, &format!("cost[{group}]"), values, n);
    }
    if let Some(latency) = &s.latency {
        check_series(&mut errors, "latency.p50_ms", &latency.p50_ms, n);
        check_series(&mut errors, "latency.p95_ms", &latency.p95_ms, n);
    }
    check_totals(&mut errors, "totals", &summary.totals);
    let mut keys = BTreeSet::new();
    for group in &summary.groups {
        if !keys.insert(group.key.as_str()) {
            errors.push(format!("duplicate group key {:?}", group.key));
        }
        check_totals(
            &mut errors,
            &format!("group {:?}", group.key),
            &group.totals,
        );
        if !(0.0..=1.0 + 1e-9).contains(&group.share) {
            errors.push(format!("group {:?}: share outside 0..1", group.key));
        }
    }
    errors
}

/// Parse and strictly validate a snapshot produced by [`export_usage_json`].
pub fn import_usage_json(raw: &str) -> Result<ImportedUsageSnapshot, BundleError> {
    let map = parse_envelope(raw, USAGE_SNAPSHOT_FORMAT)?;
    let summary_value = map
        .get("summary")
        .filter(|v| v.is_object())
        .ok_or_else(|| BundleError::Invalid(vec!["missing summary".into()]))?;
    let summary: UsageSummary = serde_json::from_value(summary_value.clone())
        .map_err(|e| BundleError::Invalid(vec![format!("summary: {e}")]))?;
    let mut errors = validate_usage_summary(&summary);
    let metadata = match map.get("metadata") {
        Some(m) => serde_json::from_value::<UsageSnapshotMetadata>(m.clone())
            .map_err(|e| BundleError::Invalid(vec![format!("metadata: {e}")]))?,
        None => usage_metadata(&summary),
    };
    if metadata != usage_metadata(&summary) {
        errors.push("metadata does not match the summary".into());
    }
    if !errors.is_empty() {
        return Err(BundleError::Invalid(errors));
    }
    Ok(ImportedUsageSnapshot {
        exported_at: map
            .get("exported_at")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        exported_at_ms: map
            .get("exported_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        generator: map
            .get("generator")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        metadata,
        summary,
    })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageGroupDelta {
    pub key: String,
    pub tokens_delta: f64,
    pub cost_delta: f64,
    pub requests_delta: f64,
}

/// `other - base`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSnapshotDiff {
    pub group_by_matches: bool,
    pub range_changed: bool,
    pub tokens_delta: f64,
    pub cost_delta: f64,
    pub requests_delta: f64,
    pub failed_delta: f64,
    pub added_groups: Vec<String>,
    pub removed_groups: Vec<String>,
    pub changed_groups: Vec<UsageGroupDelta>,
}

pub fn diff_usage_summaries(base: &UsageSummary, other: &UsageSummary) -> UsageSnapshotDiff {
    let base_groups: BTreeMap<&str, &UsageGroupSummary> =
        base.groups.iter().map(|g| (g.key.as_str(), g)).collect();
    let other_groups: BTreeMap<&str, &UsageGroupSummary> =
        other.groups.iter().map(|g| (g.key.as_str(), g)).collect();
    let mut diff = UsageSnapshotDiff {
        group_by_matches: base.group_by == other.group_by,
        range_changed: base.from != other.from || base.to != other.to,
        tokens_delta: other.totals.tokens - base.totals.tokens,
        cost_delta: other.totals.cost - base.totals.cost,
        requests_delta: other.totals.requests - base.totals.requests,
        failed_delta: other.totals.failed - base.totals.failed,
        ..Default::default()
    };
    for (key, group) in &other_groups {
        match base_groups.get(key) {
            None => diff.added_groups.push(key.to_string()),
            Some(old) => {
                let delta = UsageGroupDelta {
                    key: key.to_string(),
                    tokens_delta: group.totals.tokens - old.totals.tokens,
                    cost_delta: group.totals.cost - old.totals.cost,
                    requests_delta: group.totals.requests - old.totals.requests,
                };
                if delta.tokens_delta != 0.0
                    || delta.cost_delta != 0.0
                    || delta.requests_delta != 0.0
                {
                    diff.changed_groups.push(delta);
                }
            }
        }
    }
    diff.removed_groups = base_groups
        .keys()
        .filter(|k| !other_groups.contains_key(*k))
        .map(|k| k.to_string())
        .collect();
    diff
}

/* ------------------------------------------------------------------------------------------ */
/* Secret redaction                                                                             */
/* ------------------------------------------------------------------------------------------ */

const SECRET_KEYS: [&str; 16] = [
    "api-key",
    "api-keys",
    "apikey",
    "secret",
    "client-secret",
    "token",
    "access-token",
    "refresh-token",
    "id-token",
    "password",
    "authorization",
    "management-key",
    "secret-key",
    "private-key",
    "cookie",
    "bearer",
];

/// Whether a config/header field name holds a secret (`max-tokens` and friends do not).
pub fn is_secret_key(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase().replace('_', "-");
    SECRET_KEYS.contains(&n.as_str())
        || n == "set-cookie"
        || n == "credential"
        || n.ends_with("-authorization")
        || n.ends_with("-management-key")
        || n.ends_with("-secret")
        || n.ends_with("-token")
        || n.ends_with("-password")
        || n.ends_with("api-key")
        || n.contains("secret")
}

/// `scheme://user:pass@host` → `scheme://__CPAMC_REDACTED__@host`.
fn redact_url_userinfo(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let at = rest[..authority_end].rfind('@')?;
    Some(format!("{scheme}://{REDACTED_PLACEHOLDER}{}", &rest[at..]))
}

fn redact_in_place(
    value: &mut Value,
    secret_context: bool,
    path: &str,
    redacted: &mut Vec<String>,
) {
    match value {
        Value::String(s) if secret_context => {
            if !s.is_empty() && s != REDACTED_PLACEHOLDER {
                *s = REDACTED_PLACEHOLDER.to_string();
                redacted.push(path.to_string());
            }
        }
        Value::String(s) => {
            if let Some(r) = redact_url_userinfo(s) {
                *s = r;
                redacted.push(path.to_string());
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                redact_in_place(item, secret_context, &format!("{path}[{i}]"), redacted);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                redact_in_place(item, is_secret_key(key), &child, redacted);
            }
        }
        _ => {}
    }
}

/// Redact secrets in a JSON tree; returns the redacted paths.
pub fn redact_secrets(value: &mut Value) -> Vec<String> {
    let mut redacted = Vec::new();
    redact_in_place(value, false, "", &mut redacted);
    redacted
}

/// Paths holding [`REDACTED_PLACEHOLDER`] (in whole or as URL userinfo).
pub fn find_redacted(value: &Value) -> Vec<String> {
    fn walk(value: &Value, path: &str, out: &mut Vec<String>) {
        match value {
            Value::String(s) if s.contains(REDACTED_PLACEHOLDER) => out.push(path.to_string()),
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    walk(item, &format!("{path}[{i}]"), out);
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    walk(
                        v,
                        &if path.is_empty() {
                            k.clone()
                        } else {
                            format!("{path}.{k}")
                        },
                        out,
                    );
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, "", &mut out);
    out
}

fn redact_provider(entry: &ProviderEntry) -> Result<ProviderEntry, BundleError> {
    let mut value = serde_json::to_value(entry).map_err(|e| BundleError::Json(e.to_string()))?;
    redact_secrets(&mut value);
    serde_json::from_value(value).map_err(|e| BundleError::Json(e.to_string()))
}

/* ------------------------------------------------------------------------------------------ */
/* Workspace bundle                                                                             */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceBundle {
    pub format: String,
    pub version: u64,
    pub generator: String,
    pub exported_at: String,
    pub exported_at_ms: i64,
    pub redacted: bool,
    pub redacted_fields: usize,
    /// The complete v8 configuration document.
    pub config: Value,
    pub routing: RoutingSettings,
    pub providers: Vec<ProviderEntry>,
}

/// Current state an import is compared with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkspaceSnapshot {
    pub config: Value,
    pub routing: RoutingSettings,
    pub providers: Vec<ProviderEntry>,
}

impl WorkspaceSnapshot {
    /// Derive routing and providers from a v8 config document.
    pub fn from_config(config: &Value) -> Self {
        Self {
            config: config.clone(),
            routing: read_routing_settings(config),
            providers: providers_from_config(config),
        }
    }
}

pub fn export_workspace_bundle(
    config: &ConfigDocument,
    routing: &RoutingSettings,
    providers: &[ProviderEntry],
    redact_secrets_flag: bool,
) -> Result<String, BundleError> {
    export_workspace_bundle_at(
        config,
        routing,
        providers,
        redact_secrets_flag,
        super::http::now_ms(),
    )
}

/// Bundle export; with `redact = true` (the default to offer) every API key, token, password
/// and URL credential is replaced by [`REDACTED_PLACEHOLDER`].
pub fn export_workspace_bundle_at(
    config: &ConfigDocument,
    routing: &RoutingSettings,
    providers: &[ProviderEntry],
    redact: bool,
    exported_at_ms: i64,
) -> Result<String, BundleError> {
    let mut config_value = config.value.clone();
    let mut providers = providers.to_vec();
    let mut redacted_fields = 0;
    if redact {
        redacted_fields += redact_secrets(&mut config_value).len();
        providers = providers
            .iter()
            .map(redact_provider)
            .collect::<Result<_, _>>()?;
    }
    let bundle = WorkspaceBundle {
        format: WORKSPACE_BUNDLE_FORMAT.into(),
        version: BUNDLE_VERSION,
        generator: GENERATOR.into(),
        exported_at: rfc3339(exported_at_ms),
        exported_at_ms,
        redacted: redact,
        redacted_fields,
        config: config_value,
        routing: routing.clone(),
        providers,
    };
    serde_json::to_string_pretty(&bundle).map_err(|e| BundleError::Json(e.to_string()))
}

pub fn parse_workspace_bundle(raw: &str) -> Result<WorkspaceBundle, BundleError> {
    let map = parse_envelope(raw, WORKSPACE_BUNDLE_FORMAT)?;
    let bundle: WorkspaceBundle = serde_json::from_value(Value::Object(map))
        .map_err(|e| BundleError::Invalid(vec![e.to_string()]))?;
    let mut errors = Vec::new();
    if !bundle.config.is_object() {
        errors.push("config must be an object".to_string());
    }
    let mut identities = BTreeSet::new();
    for p in &bundle.providers {
        if !super::providers::PROVIDER_FAMILIES.contains(&p.family.as_str()) {
            errors.push(format!(
                "provider {:?}: unknown family {:?}",
                p.name, p.family
            ));
        }
        if !identities.insert(p.identity()) {
            errors.push(format!("duplicate provider {}", p.identity()));
        }
    }
    if errors.is_empty() {
        Ok(bundle)
    } else {
        Err(BundleError::Invalid(errors))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Removed,
    Changed,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProviderChange {
    pub identity: String,
    pub family: String,
    pub name: String,
    pub kind: ChangeKind,
    /// Changed fields (for `Changed`).
    pub fields: Vec<String>,
    /// Secrets in the bundle that are placeholders and would keep the current value.
    pub redacted_secrets: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldChange {
    pub field: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfigKeyChange {
    pub path: String,
    pub kind: ChangeKind,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WorkspaceImportDiff {
    pub exported_at: String,
    pub redacted: bool,
    pub providers: Vec<ProviderChange>,
    pub routing_changes: Vec<FieldChange>,
    /// Config leaves outside `api-keys` and `routing` (covered above).
    pub config_changes: Vec<ConfigKeyChange>,
    pub redacted_paths: Vec<String>,
    pub warnings: Vec<String>,
}

impl WorkspaceImportDiff {
    pub fn has_changes(&self) -> bool {
        self.providers
            .iter()
            .any(|p| p.kind != ChangeKind::Unchanged)
            || !self.routing_changes.is_empty()
            || !self.config_changes.is_empty()
    }

    pub fn count(&self, kind: ChangeKind) -> usize {
        self.providers.iter().filter(|p| p.kind == kind).count()
    }
}

/// Compare two values while ignoring what redaction hid.
///
/// - A whole-value placeholder matches any non-empty current string (the secret itself).
/// - A placeholder embedded in a URL (`http://__CPAMC_REDACTED__@host:port`) only hides the
///   userinfo: the current value is redacted the same way and must then match exactly, so a
///   changed host, port or path is still reported.
fn same_ignoring_redacted(current: &Value, imported: &Value) -> bool {
    match (current, imported) {
        (_, Value::String(s)) if s == REDACTED_PLACEHOLDER => {
            matches!(current, Value::String(c) if !c.is_empty())
        }
        (_, Value::String(s)) if s.contains(REDACTED_PLACEHOLDER) => match current {
            Value::String(c) => redact_url_userinfo(c).as_deref().unwrap_or(c) == s,
            _ => false,
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_ignoring_redacted(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && b.iter()
                    .all(|(k, v)| a.get(k).is_some_and(|c| same_ignoring_redacted(c, v)))
        }
        _ => current == imported,
    }
}

fn provider_field_values(p: &ProviderEntry) -> Vec<(&'static str, Value)> {
    vec![
        ("base_url", json!(p.base_url)),
        ("prefix", json!(p.prefix)),
        ("priority", json!(p.priority)),
        ("disabled", json!(p.disabled)),
        ("proxy_url", json!(p.proxy_url)),
        ("keys", serde_json::to_value(&p.keys).unwrap_or_default()),
        (
            "models",
            serde_json::to_value(&p.models).unwrap_or_default(),
        ),
        ("headers", json!(p.headers)),
        ("excluded_models", json!(p.excluded_models)),
        ("extra", Value::Object(p.extra.clone())),
    ]
}

/// Flatten objects to dotted leaf paths (arrays and scalars are leaves).
fn flatten(value: &Value, prefix: &str, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (k, v) in map {
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(v, &path, out);
            }
        }
        other => {
            out.insert(prefix.to_string(), other.clone());
        }
    }
}

fn config_leaves(config: &Value) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    if let Value::Object(map) = config {
        for (k, v) in map {
            if k == "api-keys" || k == "routing" {
                continue;
            }
            flatten(v, k, &mut out);
        }
    }
    out
}

/// Dry-run import: what applying `raw_json` would change, without touching the backend.
pub fn preview_workspace_import(
    current: &WorkspaceSnapshot,
    raw_json: &str,
) -> Result<WorkspaceImportDiff, BundleError> {
    let bundle = parse_workspace_bundle(raw_json)?;
    let mut diff = WorkspaceImportDiff {
        exported_at: bundle.exported_at.clone(),
        redacted: bundle.redacted,
        ..Default::default()
    };

    // Providers.
    let current_by_id: BTreeMap<String, &ProviderEntry> = current
        .providers
        .iter()
        .map(|p| (p.identity(), p))
        .collect();
    let mut seen = BTreeSet::new();
    for imported in &bundle.providers {
        let id = imported.identity();
        seen.insert(id.clone());
        let imported_value = serde_json::to_value(imported).unwrap_or_default();
        let redacted_secrets = find_redacted(&imported_value).len();
        let (kind, fields) = match current_by_id.get(&id) {
            None => (ChangeKind::Added, Vec::new()),
            Some(existing) => {
                let fields: Vec<String> = provider_field_values(existing)
                    .into_iter()
                    .zip(provider_field_values(imported))
                    .filter(|((_, a), (_, b))| !same_ignoring_redacted(a, b))
                    .map(|((name, _), _)| name.to_string())
                    .collect();
                if fields.is_empty() {
                    (ChangeKind::Unchanged, fields)
                } else {
                    (ChangeKind::Changed, fields)
                }
            }
        };
        if kind == ChangeKind::Added && redacted_secrets > 0 {
            diff.warnings.push(format!(
                "New provider {id} has {redacted_secrets} redacted secret(s); enter them before applying."
            ));
        }
        diff.providers.push(ProviderChange {
            identity: id,
            family: imported.family.clone(),
            name: imported.name.clone(),
            kind,
            fields,
            redacted_secrets,
        });
    }
    for p in &current.providers {
        let id = p.identity();
        if !seen.contains(&id) {
            diff.providers.push(ProviderChange {
                identity: id,
                family: p.family.clone(),
                name: p.name.clone(),
                kind: ChangeKind::Removed,
                fields: Vec::new(),
                redacted_secrets: 0,
            });
        }
    }
    let removed = diff.count(ChangeKind::Removed);
    if removed > 0 {
        diff.warnings.push(format!(
            "{removed} provider(s) exist here but not in the bundle and would be removed."
        ));
    }

    // Routing.
    let (a, b) = (&current.routing, &bundle.routing);
    let mut push = |field: &str, from: String, to: String| {
        if from != to {
            diff.routing_changes.push(FieldChange {
                field: field.into(),
                from,
                to,
            });
        }
    };
    push(
        "strategy",
        a.strategy.as_str().into(),
        b.strategy.as_str().into(),
    );
    push(
        "session_affinity",
        a.session_affinity.to_string(),
        b.session_affinity.to_string(),
    );
    push(
        "request_retry",
        a.request_retry.to_string(),
        b.request_retry.to_string(),
    );
    push(
        "max_retry_credentials",
        a.max_retry_credentials.to_string(),
        b.max_retry_credentials.to_string(),
    );

    // Other config keys.
    let before = config_leaves(&current.config);
    let after = config_leaves(&bundle.config);
    for (path, value) in &after {
        match before.get(path) {
            None => diff.config_changes.push(ConfigKeyChange {
                path: path.clone(),
                kind: ChangeKind::Added,
            }),
            Some(old) if !same_ignoring_redacted(old, value) => {
                diff.config_changes.push(ConfigKeyChange {
                    path: path.clone(),
                    kind: ChangeKind::Changed,
                })
            }
            _ => {}
        }
    }
    for path in before.keys().filter(|p| !after.contains_key(*p)) {
        diff.config_changes.push(ConfigKeyChange {
            path: path.clone(),
            kind: ChangeKind::Removed,
        });
    }

    // Redaction. `bundle.providers` repeats the groups already inside `bundle.config.api-keys`;
    // count a provider's placeholders only when its group is not in the config, so one secret
    // is never reported twice.
    let mut redacted_paths = find_redacted(&bundle.config);
    let in_config: BTreeSet<String> = providers_from_config(&bundle.config)
        .iter()
        .map(ProviderEntry::identity)
        .collect();
    for (i, p) in bundle.providers.iter().enumerate() {
        if in_config.contains(&p.identity()) {
            continue;
        }
        let value = serde_json::to_value(p).unwrap_or_default();
        redacted_paths.extend(
            find_redacted(&value)
                .into_iter()
                .map(|path| format!("providers[{i}].{path}")),
        );
    }
    let mut unique = BTreeSet::new();
    redacted_paths.retain(|path| unique.insert(path.clone()));
    if !redacted_paths.is_empty() {
        diff.warnings.insert(
            0,
            format!(
                "This bundle contains {} redacted secret(s). Placeholders are never written; \
                 existing values are kept and missing ones must be re-entered.",
                redacted_paths.len()
            ),
        );
    }
    diff.redacted_paths = redacted_paths;
    Ok(diff)
}

/* ------------------------------------------------------------------------------------------ */
/* Downloads                                                                                    */
/* ------------------------------------------------------------------------------------------ */

/// Offer `content` as a file download in the browser (Blob + object URL + temporary anchor).
#[cfg(target_arch = "wasm32")]
pub fn trigger_browser_download(filename: &str, mime: &str, content: &str) -> Result<(), String> {
    use wasm_bindgen::{JsCast, JsValue};

    let err = |v: JsValue| {
        v.as_string()
            .unwrap_or_else(|| "download failed".to_string())
    };
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;

    let parts = js_sys::Array::new();
    parts.push(&JsValue::from_str(content));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(mime);
    let blob = web_sys::Blob::new_with_str_sequence_and_options(&parts, &options).map_err(err)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(err)?;

    let call = |target: &JsValue, method: &str, args: &[JsValue]| -> Result<JsValue, String> {
        let f = js_sys::Reflect::get(target, &method.into()).map_err(err)?;
        let f: js_sys::Function = f
            .dyn_into()
            .map_err(|_| format!("{method} is not a function"))?;
        let array = js_sys::Array::new();
        for a in args {
            array.push(a);
        }
        f.apply(target, &array).map_err(err)
    };
    let anchor: web_sys::HtmlAnchorElement = call(&document, "createElement", &["a".into()])?
        .dyn_into()
        .map_err(|_| "createElement did not return an anchor".to_string())?;
    anchor.set_href(&url);
    anchor.set_download(filename);
    let _ = js_sys::Reflect::set(&anchor, &"rel".into(), &"noopener".into());
    let body = js_sys::Reflect::get(&document, &"body".into()).map_err(err)?;
    call(&body, "appendChild", &[anchor.clone().into()])?;
    let clicked = call(&anchor, "click", &[]);
    let _ = call(&anchor, "remove", &[]);
    let _ = web_sys::Url::revoke_object_url(&url);
    clicked.map(|_| ())
}

/// Native counterpart: write the export to `path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn save_export(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    std::fs::write(path, content)
}

/// `cpamc-usage-model-2026-11-29.json` style names.
pub fn export_filename(kind: &str, extension: &str, exported_at_ms: i64) -> String {
    let date = rfc3339(exported_at_ms)
        .get(..10)
        .unwrap_or("export")
        .to_string();
    format!("cpamc-{kind}-{date}.{extension}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::{UsageBucket, UsageLatencySeries};
    use crate::api::types::{UsageModelSummary, UsageSeries, UsageTypeSeries};

    fn summary() -> UsageSummary {
        let totals = |tokens: f64, requests: f64, cost: f64| UsageTotals {
            tokens,
            requests,
            cost,
            output: tokens / 2.0,
            failed: 1.0,
            ..Default::default()
        };
        UsageSummary {
            from: 1_700_000_000_000,
            to: 1_700_172_800_000,
            group_by: UsageGroupBy::Client,
            bucket: UsageBucket::Day,
            totals: totals(300.0, 6.0, 1.25),
            groups: vec![
                UsageGroupSummary {
                    key: "team, \"alpha\"".into(),
                    totals: totals(200.0, 4.0, 1.0),
                    share: 0.75,
                    models: vec![UsageModelSummary {
                        model: "m".into(),
                        tokens: 200.0,
                        ..Default::default()
                    }],
                },
                UsageGroupSummary {
                    key: "beta".into(),
                    totals: totals(100.0, 2.0, 0.25),
                    share: 0.25,
                    models: vec![],
                },
            ],
            series: UsageSeries {
                buckets: vec![1_700_000_000_000, 1_700_086_400_000],
                groups: [("beta".to_string(), vec![60.0, 40.0])]
                    .into_iter()
                    .collect(),
                cost: [("beta".to_string(), vec![0.125, 0.25])]
                    .into_iter()
                    .collect(),
                types: UsageTypeSeries {
                    input: vec![1.0, 2.0],
                    cache_read: vec![0.0, 0.0],
                    cache_write: vec![0.0, 0.0],
                    output: vec![3.0, 4.0],
                },
                requests: vec![3.0, 3.0],
                latency: Some(UsageLatencySeries {
                    p50_ms: vec![10.0, 11.0],
                    p95_ms: vec![90.0, 95.0],
                }),
            },
        }
    }

    #[test]
    fn csv_round_trip_preserves_group_totals() {
        let s = summary();
        let csv = export_usage_csv(&s);
        assert!(csv.contains("\"team, \"\"alpha\"\"\""));
        let imported = import_usage_csv(&csv).unwrap();
        assert_eq!(imported.group_by, UsageGroupBy::Client);
        assert_eq!(imported.totals.as_ref(), Some(&s.totals));
        let expected: Vec<UsageGroupSummary> = s
            .groups
            .iter()
            .cloned()
            .map(|g| UsageGroupSummary {
                models: vec![],
                ..g
            })
            .collect();
        assert_eq!(imported.groups, expected);

        let series = export_usage_series_csv(&s);
        let rows = parse_csv(&series).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1][1], "2023-11-14T22:13:20.000Z");
        assert_eq!(rows[2][3], "40");
    }

    #[test]
    fn csv_import_rejects_malformed_input() {
        assert!(matches!(import_usage_csv(""), Err(BundleError::Csv(_))));
        assert!(matches!(
            import_usage_csv("a,b\r\n"),
            Err(BundleError::Csv(_))
        ));
        let mut csv = export_usage_csv(&summary());
        csv = csv.replacen(",200,", ",-200,", 1);
        assert!(matches!(
            import_usage_csv(&csv),
            Err(BundleError::Invalid(_))
        ));
        assert!(matches!(parse_csv("\"open"), Err(BundleError::Csv(_))));
        assert!(matches!(parse_csv("a\"b"), Err(BundleError::Csv(_))));
        let dup = export_usage_csv(&summary()) + "group,client,beta,1,0,0,0,0,0,1,0,0,0,0,0,0\r\n";
        assert!(matches!(
            import_usage_csv(&dup),
            Err(BundleError::Invalid(_))
        ));
    }

    #[test]
    fn json_round_trip_and_validation() {
        let s = summary();
        let raw = export_usage_json_at(&s, 1_764_400_000_000).unwrap();
        let imported = import_usage_json(&raw).unwrap();
        assert_eq!(imported.summary, s);
        assert_eq!(imported.generator, GENERATOR);
        assert_eq!(imported.exported_at, "2025-11-29T07:06:40.000Z");
        assert_eq!(imported.metadata.bucket_count, 2);

        let mut v: Value = serde_json::from_str(&raw).unwrap();
        v["format"] = json!("something_else");
        assert!(matches!(
            import_usage_json(&v.to_string()),
            Err(BundleError::UnsupportedFormat { .. })
        ));
        v["format"] = json!(USAGE_SNAPSHOT_FORMAT);
        v["version"] = json!(2);
        assert_eq!(
            import_usage_json(&v.to_string()),
            Err(BundleError::UnsupportedVersion(2))
        );
        v["version"] = json!(1);
        v["summary"]["series"]["requests"] = json!([1]);
        assert!(matches!(
            import_usage_json(&v.to_string()),
            Err(BundleError::Invalid(_))
        ));
        v["summary"]["series"]["requests"] = json!([3, 3]);
        v["metadata"]["group_count"] = json!(9);
        assert!(matches!(
            import_usage_json(&v.to_string()),
            Err(BundleError::Invalid(_))
        ));
        assert!(matches!(import_usage_json("{"), Err(BundleError::Json(_))));
        assert!(matches!(
            import_usage_json("[]"),
            Err(BundleError::Invalid(_))
        ));
    }

    #[test]
    fn usage_diff() {
        let base = summary();
        let mut other = summary();
        other.totals.tokens += 50.0;
        other.groups[1].totals.tokens += 50.0;
        other.groups.remove(0);
        other.groups.push(UsageGroupSummary {
            key: "gamma".into(),
            ..Default::default()
        });
        let d = diff_usage_summaries(&base, &other);
        assert_eq!(d.tokens_delta, 50.0);
        assert_eq!(d.added_groups, vec!["gamma"]);
        assert_eq!(d.removed_groups, vec!["team, \"alpha\""]);
        assert_eq!(d.changed_groups.len(), 1);
        assert_eq!(d.changed_groups[0].tokens_delta, 50.0);
        assert!(d.group_by_matches && !d.range_changed);
    }

    fn workspace_config() -> Value {
        json!({
            "requests": {"proxy-url": "http://user:hunter2@proxy:8080"},
            "access": {"api-keys": ["client-key-1", "client-key-2"]},
            "management": {"secret-key": "mgmt-secret", "allow-remote": true},
            "observability": {"logs": {"debug": false, "request-log": true,
                "logs-max-total-size-mb": 5}},
            "routing": {"strategy": "round-robin"},
            "api-keys": {"codex": [{"name": "main", "base-url": "https://c",
                "keys": [{"api-key": "sk-live-1"}], "headers": {"Authorization": "Bearer x", "X-Trace": "1"}}]}
        })
    }

    fn export(redact: bool) -> String {
        let config = ConfigDocument::new(workspace_config());
        let snapshot = WorkspaceSnapshot::from_config(&config.value);
        export_workspace_bundle_at(&config, &snapshot.routing, &snapshot.providers, redact, 0)
            .unwrap()
    }

    #[test]
    fn workspace_export_redacts_secrets() {
        let raw = export(true);
        for secret in [
            "client-key-1",
            "client-key-2",
            "mgmt-secret",
            "hunter2",
            "sk-live-1",
            "Bearer x",
        ] {
            assert!(!raw.contains(secret), "{secret} leaked");
        }
        let bundle = parse_workspace_bundle(&raw).unwrap();
        assert!(bundle.redacted);
        assert_eq!(
            bundle.config["requests"]["proxy-url"],
            format!("http://{REDACTED_PLACEHOLDER}@proxy:8080")
        );
        assert_eq!(
            bundle.config["observability"]["logs"]["logs-max-total-size-mb"], 5,
            "non-secrets kept"
        );
        assert_eq!(bundle.config["management"]["allow-remote"], true);
        assert_eq!(bundle.providers[0].headers["X-Trace"], "1");
        assert_eq!(bundle.providers[0].keys[0].api_key, REDACTED_PLACEHOLDER);
        assert!(bundle.redacted_fields >= 6);

        let plain = export(false);
        assert!(plain.contains("sk-live-1"));
        assert!(!parse_workspace_bundle(&plain).unwrap().redacted);
        assert!(is_secret_key("client_secret") && is_secret_key("X-Api-Key"));
        assert!(!is_secret_key("max-tokens") && !is_secret_key("request-log"));
    }

    #[test]
    fn workspace_import_preview_is_a_dry_run_diff() {
        let current = WorkspaceSnapshot::from_config(&workspace_config());

        // Redacted bundle of the same workspace: nothing changes, but secrets are flagged.
        let same = preview_workspace_import(&current, &export(true)).unwrap();
        assert!(!same.has_changes(), "{same:?}");
        assert_eq!(same.count(ChangeKind::Unchanged), 1);
        assert!(!same.redacted_paths.is_empty());
        assert!(same.warnings[0].contains("redacted"));

        // Edited bundle.
        let mut bundle: Value = serde_json::from_str(&export(true)).unwrap();
        bundle["routing"]["strategy"] = json!("fill-first");
        bundle["config"]["observability"]["logs"]["debug"] = json!(true);
        bundle["config"]["new-flag"] = json!(1);
        bundle["providers"][0]["priority"] = json!(3);
        let mut added = bundle["providers"][0].clone();
        added["family"] = json!("claude");
        added["name"] = json!("fresh");
        bundle["providers"].as_array_mut().unwrap().push(added);
        let diff = preview_workspace_import(&current, &bundle.to_string()).unwrap();
        assert!(diff.has_changes());
        assert_eq!(
            diff.routing_changes,
            vec![FieldChange {
                field: "strategy".into(),
                from: "round-robin".into(),
                to: "fill-first".into()
            }]
        );
        let changed = diff
            .providers
            .iter()
            .find(|p| p.identity == "codex:main")
            .unwrap();
        assert_eq!(
            (changed.kind, changed.fields.clone()),
            (ChangeKind::Changed, vec!["priority".to_string()])
        );
        assert_eq!(diff.count(ChangeKind::Added), 1);
        assert!(diff.warnings.iter().any(|w| w.contains("claude:fresh")));
        assert!(diff.config_changes.contains(&ConfigKeyChange {
            path: "observability.logs.debug".into(),
            kind: ChangeKind::Changed
        }));
        assert!(diff.config_changes.contains(&ConfigKeyChange {
            path: "new-flag".into(),
            kind: ChangeKind::Added
        }));

        // A provider missing from the bundle would be removed.
        let mut empty: Value = serde_json::from_str(&export(false)).unwrap();
        empty["providers"] = json!([]);
        let diff = preview_workspace_import(&current, &empty.to_string()).unwrap();
        assert_eq!(diff.count(ChangeKind::Removed), 1);

        // Malformed bundles.
        assert!(matches!(
            preview_workspace_import(&current, "{}"),
            Err(BundleError::UnsupportedFormat { .. })
        ));
        let mut dup: Value = serde_json::from_str(&export(false)).unwrap();
        let first = dup["providers"][0].clone();
        dup["providers"].as_array_mut().unwrap().push(first);
        assert!(matches!(
            preview_workspace_import(&current, &dup.to_string()),
            Err(BundleError::Invalid(_))
        ));
    }

    #[test]
    fn csv_export_neutralizes_formula_cells_and_round_trips() {
        let mut s = summary();
        let keys = [
            "=HYPERLINK(\"http://x\")",
            "+1",
            "-2",
            "@SUM(A1)",
            "\tTab",
            "'quoted",
            "''",
            "plain",
        ];
        s.groups = keys
            .iter()
            .map(|k| UsageGroupSummary {
                key: (*k).into(),
                ..Default::default()
            })
            .collect();
        s.series.groups = [("=evil()".to_string(), vec![1.0, 2.0])]
            .into_iter()
            .collect();
        s.series.cost.clear();
        let csv = export_usage_csv(&s);
        let rows = parse_csv(&csv).unwrap();
        for row in &rows[1..rows.len() - 1] {
            let key = &row[2];
            assert!(
                !key.starts_with(FORMULA_TRIGGERS),
                "{key:?} is a live formula"
            );
        }
        // Numeric columns stay clean.
        assert!(rows[1][3..].iter().all(|v| v.parse::<f64>().is_ok()));
        let imported = import_usage_csv(&csv).unwrap();
        let back: Vec<&str> = imported.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(back, keys);

        let series = parse_csv(&export_usage_series_csv(&s)).unwrap();
        assert_eq!(series[1][2], "'=evil()");
        assert_eq!(csv_text_unescape(&series[1][2]), "=evil()");
    }

    #[test]
    fn csv_rejects_text_after_closing_quote() {
        assert!(matches!(
            parse_csv("\"abc\"def,2"),
            Err(BundleError::Csv(_))
        ));
        assert!(matches!(parse_csv("\"abc\" ,2"), Err(BundleError::Csv(_))));
        assert!(matches!(
            parse_csv("x,\"abc\"d\r\n"),
            Err(BundleError::Csv(_))
        ));
        assert_eq!(
            parse_csv("\"a,b\",\"c\"\"d\"\r\n\"e\"\n\"f\"").unwrap(),
            vec![
                vec!["a,b".to_string(), "c\"d".into()],
                vec!["e".into()],
                vec!["f".into()]
            ]
        );
        assert_eq!(
            parse_csv("\"\",x").unwrap(),
            vec![vec![String::new(), "x".into()]]
        );
    }

    #[test]
    fn secret_key_names_cover_auth_variants() {
        for name in [
            "Proxy-Authorization",
            "x-goog-authorization",
            "X-Management-Key",
            "x-cpa-management-key",
            "Set-Cookie",
            "credential",
        ] {
            assert!(is_secret_key(name), "{name}");
        }
        for name in [
            "credentials-dir",
            "max-tokens",
            "request-log",
            "authorization-mode",
        ] {
            assert!(!is_secret_key(name), "{name}");
        }
    }

    #[test]
    fn redacted_url_placeholder_still_reports_host_changes() {
        let current = json!("http://user:pw@proxy-a:8080");
        let same = json!(format!("http://{REDACTED_PLACEHOLDER}@proxy-a:8080"));
        let other_host = json!(format!("http://{REDACTED_PLACEHOLDER}@proxy-b:8080"));
        let other_port = json!(format!("http://{REDACTED_PLACEHOLDER}@proxy-a:9090"));
        assert!(same_ignoring_redacted(&current, &same));
        assert!(!same_ignoring_redacted(&current, &other_host));
        assert!(!same_ignoring_redacted(&current, &other_port));
        // A current URL without credentials does not match a redacted one.
        assert!(!same_ignoring_redacted(
            &json!("http://proxy-a:8080"),
            &same
        ));
        // Whole-value placeholders only stand in for a non-empty string.
        let whole = json!(REDACTED_PLACEHOLDER);
        assert!(same_ignoring_redacted(&json!("sk-1"), &whole));
        assert!(!same_ignoring_redacted(&json!(""), &whole));
        assert!(!same_ignoring_redacted(&Value::Null, &whole));
        assert!(!same_ignoring_redacted(&json!(5), &whole));

        // End to end: a bundle that moves the proxy is a config change.
        let current = WorkspaceSnapshot::from_config(&workspace_config());
        let mut bundle: Value = serde_json::from_str(&export(true)).unwrap();
        bundle["config"]["requests"]["proxy-url"] = other_host;
        let diff = preview_workspace_import(&current, &bundle.to_string()).unwrap();
        assert!(diff.config_changes.contains(&ConfigKeyChange {
            path: "requests.proxy-url".into(),
            kind: ChangeKind::Changed
        }));
    }

    #[test]
    fn redacted_paths_are_not_double_counted() {
        let current = WorkspaceSnapshot::from_config(&workspace_config());
        let diff = preview_workspace_import(&current, &export(true)).unwrap();
        let unique: BTreeSet<&String> = diff.redacted_paths.iter().collect();
        assert_eq!(unique.len(), diff.redacted_paths.len());
        // The codex key lives in config.api-keys; bundle.providers must not count it again.
        assert!(
            !diff
                .redacted_paths
                .iter()
                .any(|p| p.starts_with("providers["))
        );
        let key_paths = diff
            .redacted_paths
            .iter()
            .filter(|p| p.starts_with("api-keys.codex"))
            .count();
        assert_eq!(key_paths, 2, "{:?}", diff.redacted_paths);
        // proxy-url, 2 client keys, management secret, codex api-key, codex Authorization.
        assert_eq!(diff.redacted_paths.len(), 6, "{:?}", diff.redacted_paths);
        assert!(diff.warnings[0].contains(" 6 redacted"));

        // A provider only present in `bundle.providers` is still counted.
        let mut bundle: Value = serde_json::from_str(&export(true)).unwrap();
        let mut extra = bundle["providers"][0].clone();
        extra["name"] = json!("only-in-providers");
        bundle["providers"].as_array_mut().unwrap().push(extra);
        let diff = preview_workspace_import(&current, &bundle.to_string()).unwrap();
        assert!(
            diff.redacted_paths
                .iter()
                .any(|p| p.starts_with("providers[1]."))
        );
    }

    #[test]
    fn filenames() {
        assert_eq!(
            export_filename("usage", "csv", 1_764_400_000_000),
            "cpamc-usage-2025-11-29.csv"
        );
    }
}
