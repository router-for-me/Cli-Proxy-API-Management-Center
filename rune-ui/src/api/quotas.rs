//! Credentials (auth files) and quota: listing, plugin quota checks, cooldown resets and
//! reset-countdown helpers.

use serde_json::{Value, json};

use super::http::{ApiClient, ApiError, ApiRequest, encode_segment};
use super::json::{flag, integer, opt_text, text, timestamp_ms};
pub use super::quota_providers::{
    can_fetch_quota, fetch_credential_quota, is_built_in_quota_provider, is_plugin_quota_file,
    resolve_quota_provider,
};
use super::types::{
    AuthFileCooldown, AuthFileItem, PluginList, QuotaBucket, QuotaSnapshot, RecentRequestBucket,
};

/* ------------------------------------------------------------------------------------------ */
/* Credentials                                                                                  */
/* ------------------------------------------------------------------------------------------ */

/// `GET /credentials`.
pub async fn list_credentials(client: &ApiClient) -> Result<Vec<AuthFileItem>, ApiError> {
    Ok(normalize_credentials(
        &client.get_json("/credentials").await?,
    ))
}

/// One credential by name (`GET /credentials?name=`).
pub async fn get_credential(
    client: &ApiClient,
    name: &str,
) -> Result<Option<AuthFileItem>, ApiError> {
    let data = client
        .send_json(ApiRequest::get("/credentials").query("name", name))
        .await?;
    Ok(normalize_credentials(&data)
        .into_iter()
        .find(|f| f.name == name))
}

pub fn normalize_credentials(data: &Value) -> Vec<AuthFileItem> {
    let observed_at = opt_text(data.get("observed_at"));
    data.get("files")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(|f| normalize_credential(f, observed_at.as_deref()))
                .collect()
        })
        .unwrap_or_default()
}

fn auth_index(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn count(value: Option<&Value>) -> Option<u64> {
    integer(value).filter(|v| *v >= 0).map(|v| v as u64)
}

fn normalize_cooldowns(value: Option<&Value>) -> Option<Vec<AuthFileCooldown>> {
    let items = value?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|entry| {
                let r = entry.as_object()?;
                let scope = text(r.get("scope"));
                if scope != "model" && scope != "credential" {
                    return None;
                }
                let remaining = integer(r.get("remaining_seconds")).filter(|s| *s > 0)?;
                let retry_at = opt_text(r.get("retry_at"))?;
                Some(AuthFileCooldown {
                    scope,
                    model_key: opt_text(r.get("model_key")),
                    reason: text(r.get("reason")),
                    retry_at,
                    remaining_seconds: remaining,
                    backoff_level: integer(r.get("backoff_level")),
                    http_status: integer(r.get("http_status")).and_then(|s| u16::try_from(s).ok()),
                })
            })
            .collect(),
    )
}

/// `recent_requests` buckets (`{time, success, failed}`), oldest first. A plain boolean entry
/// (older/alternate shape) counts as one success or one failure.
pub fn normalize_recent_request_buckets(value: Option<&Value>) -> Vec<RecentRequestBucket> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            Value::Bool(ok) => Some(RecentRequestBucket {
                time: None,
                success: u64::from(*ok),
                failed: u64::from(!*ok),
            }),
            Value::Object(r) => Some(RecentRequestBucket {
                time: opt_text(r.get("time")),
                success: count(r.get("success")).unwrap_or(0),
                failed: count(r.get("failed")).unwrap_or(0),
            }),
            _ => None,
        })
        .collect()
}

/// One strip entry per non-idle bucket: `true` when the bucket had no failures.
pub fn recent_request_outcomes(buckets: &[RecentRequestBucket]) -> Vec<bool> {
    buckets
        .iter()
        .filter(|b| !b.is_idle())
        .map(|b| b.failed == 0)
        .collect()
}

fn nested_opt_text(r: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    let sub_maps: Vec<&serde_json::Map<String, Value>> = [
        Some(r),
        r.get("id_token").and_then(Value::as_object),
        r.get("metadata").and_then(Value::as_object),
        r.get("attributes").and_then(Value::as_object),
        r.get("oauth").and_then(Value::as_object),
        r.get("user").and_then(Value::as_object),
    ]
    .into_iter()
    .flatten()
    .collect();
    for map in sub_maps {
        for key in keys {
            if let Some(v) = opt_text(map.get(*key)) {
                return Some(v);
            }
        }
    }
    None
}

fn nested_flag(r: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    let sub_maps: Vec<&serde_json::Map<String, Value>> = [
        Some(r),
        r.get("metadata").and_then(Value::as_object),
        r.get("attributes").and_then(Value::as_object),
    ]
    .into_iter()
    .flatten()
    .collect();
    sub_maps
        .into_iter()
        .any(|map| keys.iter().any(|key| flag(map.get(*key))))
}

/// Normalize one credential. Account fields are never read (they may hold API keys).
pub fn normalize_credential(value: &Value, observed_at: Option<&str>) -> Option<AuthFileItem> {
    let r = value.as_object()?;
    let name = opt_text(r.get("name"))?;
    let modified = ["modtime", "updated_at", "last_refresh"]
        .iter()
        .find_map(|k| timestamp_ms(r.get(*k)));
    let recent_request_buckets = normalize_recent_request_buckets(
        r.get("recent_requests").or_else(|| r.get("recentRequests")),
    );
    let project_id = nested_opt_text(r, &["project_id", "projectId", "gemini_virtual_project"]);
    let chatgpt_account_id = nested_opt_text(r, &["chatgpt_account_id", "chatgptAccountId"]);
    let plan_type = nested_opt_text(r, &["plan_type", "planType"]);
    let user_id = nested_opt_text(r, &["sub", "subject", "user_id", "userId"]);
    let using_api = nested_flag(r, &["using_api", "usingApi"]);
    Some(AuthFileItem {
        name,
        auth_index: auth_index(r.get("auth_index").or_else(|| r.get("authIndex"))),
        file_type: opt_text(r.get("type")),
        provider: opt_text(r.get("provider")),
        email: opt_text(r.get("email")),
        project_id,
        size: count(r.get("size")),
        disabled: r.get("disabled") == Some(&Value::Bool(true)),
        unavailable: r.get("unavailable") == Some(&Value::Bool(true)),
        runtime_only: flag(r.get("runtime_only")),
        status: opt_text(r.get("status")),
        status_message: opt_text(r.get("status_message")),
        last_refresh: match r.get("last_refresh") {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        },
        modified,
        priority: integer(r.get("priority")),
        weight: integer(r.get("weight")),
        prefix: opt_text(r.get("prefix")),
        note: opt_text(r.get("note")),
        supports_quota: flag(r.get("supports_quota")),
        quota_provider: opt_text(r.get("quota_provider")).map(|s| s.to_ascii_lowercase()),
        quota_plugin_id: opt_text(r.get("quota_plugin_id")),
        chatgpt_account_id,
        plan_type,
        user_id,
        using_api,
        success_count: count(r.get("success")),
        failure_count: count(r.get("failed")),
        cooldowns: normalize_cooldowns(r.get("cooldowns")),
        observed_at: observed_at.map(str::to_string),
        recent_requests: recent_request_outcomes(&recent_request_buckets),
        recent_request_buckets,
    })
}

/// `POST /routing/cooldown/reset`.
pub async fn reset_cooldown(client: &ApiClient, auth_index: &str) -> Result<Vec<String>, ApiError> {
    let data = client
        .post_json(
            "/routing/cooldown/reset",
            &json!({ "auth_index": auth_index }),
        )
        .await?;
    Ok(super::json::string_list(data.get("models")))
}

/* ------------------------------------------------------------------------------------------ */
/* Plugin quota                                                                                 */
/* ------------------------------------------------------------------------------------------ */

/// The quota plugin for a credential: the host's selection first, else a plugin declaring the
/// credential's quota provider (or matching id / OAuth provider / sole quota plugin).
pub fn resolve_quota_plugin(file: &AuthFileItem, plugins: Option<&PluginList>) -> Option<String> {
    if let Some(id) = file.quota_plugin_id.as_ref().filter(|s| !s.is_empty()) {
        return Some(id.clone());
    }
    let provider = file.quota_provider.as_deref()?;
    let list = plugins?;
    let candidates: Vec<_> = list.plugins.iter().filter(|p| p.supports_quota).collect();
    candidates
        .iter()
        .find(|p| p.quota_provider.as_deref() == Some(provider))
        .or_else(|| {
            candidates
                .iter()
                .find(|p| p.id.eq_ignore_ascii_case(provider))
        })
        .or_else(|| {
            candidates.iter().find(|p| {
                p.oauth_providers
                    .iter()
                    .any(|o| o.eq_ignore_ascii_case(provider))
            })
        })
        .or_else(|| (candidates.len() == 1).then_some(&candidates[0]))
        .map(|p| p.id.clone())
}

fn quota_fraction(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        Value::String(s) => {
            let t = s.trim();
            if let Some(p) = t.strip_suffix('%') {
                p.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(|v| v / 100.0)
            } else {
                t.parse::<f64>().ok().filter(|v| v.is_finite())
            }
        }
        _ => None,
    }
}

fn either<'a>(
    r: &'a serde_json::Map<String, Value>,
    camel: &str,
    snake: &str,
) -> Option<&'a Value> {
    r.get(camel).or_else(|| r.get(snake))
}

/// Quota groups/buckets (`buildAntigravityQuotaGroups` payload shape).
pub fn normalize_quota_payload(payload: &Value) -> Vec<QuotaBucket> {
    let Some(groups) = payload.get("groups").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut buckets = Vec::new();
    for (gi, group) in groups.iter().enumerate() {
        let Some(g) = group.as_object() else { continue };
        let group_label = opt_text(either(g, "displayName", "display_name"))
            .unwrap_or_else(|| format!("Quota Group {}", gi + 1));
        let Some(items) = g.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for (bi, bucket) in items.iter().enumerate() {
            let Some(b) = bucket.as_object() else {
                continue;
            };
            let Some(fraction) =
                quota_fraction(either(b, "remainingFraction", "remaining_fraction"))
            else {
                continue;
            };
            let window = opt_text(b.get("window"));
            let id = opt_text(either(b, "bucketId", "bucket_id")).unwrap_or_else(|| {
                format!(
                    "{}-{}-{}",
                    group_label,
                    window.as_deref().unwrap_or("bucket"),
                    bi + 1
                )
            });
            let label = opt_text(either(b, "displayName", "display_name"))
                .or_else(|| opt_text(b.get("description")))
                .or_else(|| window.clone())
                .unwrap_or_else(|| id.clone());
            let reset_time = opt_text(either(b, "resetTime", "reset_time"));
            buckets.push(QuotaBucket {
                id,
                label,
                group: Some(group_label.clone()),
                window,
                remaining_fraction: fraction.clamp(0.0, 1.0),
                reset_at_ms: reset_time
                    .as_ref()
                    .and_then(|t| timestamp_ms(Some(&Value::String(t.clone())))),
                reset_time,
                status_text: None,
                reset_label: None,
            });
        }
    }
    buckets
}

/// Plan and extra-usage details of a plugin quota payload.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuotaDetails {
    pub plan: Option<String>,
    pub extra_usage_status: Option<String>,
    pub extra_usage_detail: Option<String>,
}

fn format_metric_value(m: &serde_json::Map<String, Value>, value: f64) -> String {
    let format = text(m.get("format"));
    let currency = text(m.get("currency"));
    let mut out = if format == "currency" {
        let amount = format!("{value:.2}");
        if currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_uppercase()) {
            format!("{currency} {amount}")
        } else {
            amount
        }
    } else if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value:.2}")
    };
    if let Some(unit) = opt_text(m.get("unit")) {
        out.push(' ');
        out.push_str(&unit);
    }
    out
}

/// `summary` metrics (`normalizePluginQuotaSummary`): entries need a key, a label and a finite
/// numeric value. Rendered as `Label: value` pairs.
fn summary_text(value: Option<&Value>) -> Option<String> {
    let parts: Vec<String> = value?
        .as_array()?
        .iter()
        .filter_map(|metric| {
            let m = metric.as_object()?;
            let label = opt_text(m.get("label"))?;
            opt_text(m.get("key"))?;
            let v = m.get("value")?.as_f64().filter(|v| v.is_finite())?;
            Some(format!("{label}: {}", format_metric_value(m, v)))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn extra_usage_status(r: &serde_json::Map<String, Value>) -> Option<String> {
    let user_disabled = either(r, "userDisabled", "user_disabled") == Some(&Value::Bool(true))
        || opt_text(either(r, "disabledReason", "disabled_reason")).as_deref()
            == Some("user_disabled");
    match either(r, "isEnabled", "is_enabled") {
        _ if user_disabled => Some("Disabled".into()),
        Some(Value::Bool(true)) => Some("Enabled".into()),
        Some(Value::Bool(false)) => Some("Disabled".into()),
        _ => opt_text(r.get("status")),
    }
}

/// Plan (`subscription.plan` / `subscription.tierName` / top-level `plan`) and extra usage
/// (`extra_usage` / `extraUsage` object, else the `summary` metrics) of a plugin quota payload.
/// Absent fields stay `None`.
pub fn normalize_quota_details(payload: &Value) -> QuotaDetails {
    let Some(r) = payload.as_object() else {
        return QuotaDetails::default();
    };
    let subscription = r.get("subscription").and_then(Value::as_object);
    let plan = subscription
        .and_then(|s| {
            opt_text(s.get("plan")).or_else(|| opt_text(either(s, "tierName", "tier_name")))
        })
        .or_else(|| opt_text(r.get("plan")));
    let extra = either(r, "extraUsage", "extra_usage").and_then(Value::as_object);
    let extra_usage_status = extra.and_then(extra_usage_status);
    let extra_usage_detail = extra
        .and_then(|e| opt_text(e.get("detail")).or_else(|| opt_text(e.get("message"))))
        .or_else(|| summary_text(r.get("summary")));
    QuotaDetails {
        plan,
        extra_usage_status,
        extra_usage_detail,
    }
}

/// Fetch fresh quota through the credential's plugin (`POST /plugins/{id}/quota`).
pub async fn fetch_plugin_quota(
    client: &ApiClient,
    file: &AuthFileItem,
    plugins: Option<&PluginList>,
) -> Result<QuotaSnapshot, ApiError> {
    super::plugins::ensure_plugin_support(client)?;
    let auth_index = file
        .auth_index
        .clone()
        .ok_or_else(|| ApiError::InvalidInput("credential has no auth_index".into()))?;
    let plugin_id = resolve_quota_plugin(file, plugins)
        .ok_or_else(|| ApiError::InvalidInput("no quota plugin for this credential".into()))?;
    let path = format!("/plugins/{}/quota", encode_segment(&plugin_id));
    let payload = client
        .post_json(&path, &json!({ "auth_index": auth_index }))
        .await?;
    Ok(snapshot_from(file, Some(plugin_id), &payload))
}

/// Last cached quota (`GET /plugins/{id}/quota?auth_index=`).
pub async fn get_cached_plugin_quota(
    client: &ApiClient,
    plugin_id: &str,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    super::plugins::ensure_plugin_support(client)?;
    let auth_index = file
        .auth_index
        .clone()
        .ok_or_else(|| ApiError::InvalidInput("credential has no auth_index".into()))?;
    let path = format!("/plugins/{}/quota", encode_segment(plugin_id));
    let payload = client
        .send_json(ApiRequest::get(&path).query("auth_index", auth_index))
        .await?;
    Ok(snapshot_from(file, Some(plugin_id.to_string()), &payload))
}

/// `DELETE /plugins/{id}/quota?auth_index=`.
pub async fn reset_plugin_quota(
    client: &ApiClient,
    plugin_id: &str,
    auth_index: &str,
) -> Result<(), ApiError> {
    super::plugins::ensure_plugin_support(client)?;
    let path = format!("/plugins/{}/quota", encode_segment(plugin_id));
    client
        .send(ApiRequest::delete(&path).query("auth_index", auth_index))
        .await
        .map(|_| ())
}

fn snapshot_from(file: &AuthFileItem, plugin_id: Option<String>, payload: &Value) -> QuotaSnapshot {
    let details = normalize_quota_details(payload);
    QuotaSnapshot {
        credential: file.name.clone(),
        auth_index: file.auth_index.clone(),
        provider: file
            .quota_provider
            .clone()
            .unwrap_or_else(|| file.provider_key()),
        plugin_id,
        buckets: normalize_quota_payload(payload),
        fetched_at_ms: super::http::now_ms(),
        error: None,
        plan: details.plan,
        extra_usage_status: details.extra_usage_status,
        extra_usage_detail: details.extra_usage_detail,
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Countdown and sorting                                                                        */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuotaSort {
    #[default]
    LowestRemaining,
    SoonestReset,
    ByProvider,
}

impl QuotaSnapshot {
    /// The most exhausted window.
    pub fn lowest_remaining(&self) -> Option<f64> {
        self.buckets
            .iter()
            .map(|b| b.remaining_fraction)
            .min_by(|a, b| a.total_cmp(b))
    }

    /// The earliest reset still in the future.
    pub fn next_reset_ms(&self, now_ms: i64) -> Option<i64> {
        self.buckets
            .iter()
            .filter_map(|b| b.reset_at_ms)
            .filter(|t| *t > now_ms)
            .min()
    }
}

/// Whole seconds until `reset_at_ms`, or `None` once it has passed.
pub fn seconds_until_reset(reset_at_ms: i64, now_ms: i64) -> Option<i64> {
    let delta = reset_at_ms - now_ms;
    (delta > 0).then_some(delta / 1000)
}

/// `2d 3h`, `4h 5m`, `4h`, `12m`, `<1m`.
pub fn format_countdown(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    let days = minutes / 1440;
    let hours = (minutes % 1440) / 60;
    let mins = minutes % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 && mins > 0 {
        format!("{hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        "<1m".into()
    }
}

/// Stable sort; snapshots without data (errors, no buckets) go last.
pub fn sort_snapshots(snapshots: &mut [QuotaSnapshot], sort: QuotaSort, now_ms: i64) {
    match sort {
        QuotaSort::LowestRemaining => snapshots.sort_by(|a, b| {
            match (a.lowest_remaining(), b.lowest_remaining()) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.credential.cmp(&b.credential))
        }),
        QuotaSort::SoonestReset => snapshots.sort_by(|a, b| {
            match (a.next_reset_ms(now_ms), b.next_reset_ms(now_ms)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.credential.cmp(&b.credential))
        }),
        QuotaSort::ByProvider => snapshots.sort_by(|a, b| {
            a.provider
                .cmp(&b.provider)
                .then_with(|| a.credential.cmp(&b.credential))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::PluginEntry;

    #[test]
    fn normalizes_credentials_without_account_fields() {
        let files = normalize_credentials(&json!({
            "observed_at": "2026-11-29T10:00:00Z",
            "files": [
                {"name": "a.json", "auth_index": 7, "type": "codex", "account": "sk-secret",
                 "disabled": true, "runtime_only": "true", "priority": "3", "success": 4,
                 "quota_provider": "Copilot",
                 "cooldowns": [{"scope": "model", "model_key": "m", "retry_at": "2026-11-29T11:00:00Z",
                                "remaining_seconds": 60}, {"scope": "x"}]},
                {"type": "nameless"}
            ]
        }));
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!(f.auth_index.as_deref(), Some("7"));
        assert!(f.disabled && f.runtime_only);
        assert_eq!(f.priority, Some(3));
        assert_eq!(f.success_count, Some(4));
        assert_eq!(f.quota_provider.as_deref(), Some("copilot"));
        assert_eq!(f.cooldowns.as_ref().unwrap().len(), 1);
        assert_eq!(f.display_name(), "a");
        assert!(!serde_json::to_string(f).unwrap().contains("sk-secret"));
    }

    #[test]
    fn parses_quota_buckets_and_resolves_plugin() {
        let buckets = normalize_quota_payload(&json!({"groups": [
            {"display_name": "Pro", "buckets": [
                {"bucket_id": "d", "window": "daily", "remaining_fraction": "25%",
                 "reset_time": "2026-11-29T12:00:00Z"},
                {"remainingFraction": 1.5},
                {"window": "none"}
            ]}
        ]}));
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].remaining_fraction, 0.25);
        assert_eq!(buckets[0].label, "daily");
        assert!(buckets[0].reset_at_ms.is_some());
        assert_eq!(buckets[1].remaining_fraction, 1.0);

        let file = AuthFileItem {
            quota_provider: Some("kimi".into()),
            ..Default::default()
        };
        let plugins = PluginList {
            plugins: vec![PluginEntry {
                id: "kimi-quota".into(),
                supports_quota: true,
                quota_provider: Some("kimi".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            resolve_quota_plugin(&file, Some(&plugins)).as_deref(),
            Some("kimi-quota")
        );
        let pinned = AuthFileItem {
            quota_plugin_id: Some("host".into()),
            ..file
        };
        assert_eq!(resolve_quota_plugin(&pinned, None).as_deref(), Some("host"));
    }

    fn snap(
        name: &str,
        provider: &str,
        fraction: Option<f64>,
        reset: Option<i64>,
    ) -> QuotaSnapshot {
        QuotaSnapshot {
            credential: name.into(),
            provider: provider.into(),
            buckets: fraction
                .map(|f| {
                    vec![QuotaBucket {
                        remaining_fraction: f,
                        reset_at_ms: reset,
                        ..Default::default()
                    }]
                })
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    #[test]
    fn sorts_and_counts_down() {
        let now = 1_000_000;
        let mut list = vec![
            snap("a", "z", Some(0.9), Some(now + 7_200_000)),
            snap("b", "y", None, None),
            snap("c", "x", Some(0.1), Some(now + 60_000)),
            snap("d", "x", Some(0.5), Some(now - 1)),
        ];
        sort_snapshots(&mut list, QuotaSort::LowestRemaining, now);
        assert_eq!(
            list.iter()
                .map(|s| s.credential.as_str())
                .collect::<String>(),
            "cdab"
        );
        sort_snapshots(&mut list, QuotaSort::SoonestReset, now);
        assert_eq!(
            list.iter()
                .map(|s| s.credential.as_str())
                .collect::<String>(),
            "cabd"
        );
        sort_snapshots(&mut list, QuotaSort::ByProvider, now);
        assert_eq!(
            list.iter()
                .map(|s| s.credential.as_str())
                .collect::<String>(),
            "cdba"
        );

        assert_eq!(seconds_until_reset(now + 90_500, now), Some(90));
        assert_eq!(seconds_until_reset(now, now), None);
        assert_eq!(format_countdown(90), "1m");
        assert_eq!(format_countdown(3_600 * 26), "1d 2h");
        assert_eq!(format_countdown(3_600 * 2 + 300), "2h 5m");
        assert_eq!(format_countdown(3_600), "1h");
        assert_eq!(format_countdown(10), "<1m");
    }

    #[test]
    fn plugin_quota_calls_are_gated_on_plugin_support() {
        let client = ApiClient::new("h:1", "k");
        let file = AuthFileItem {
            name: "a.json".into(),
            auth_index: Some("1".into()),
            quota_plugin_id: Some("q".into()),
            ..Default::default()
        };
        let err = crate::api::block_on(fetch_plugin_quota(&client, &file, None)).unwrap_err();
        assert_eq!(err, ApiError::PluginsUnsupported);
        let err = crate::api::block_on(get_cached_plugin_quota(&client, "q", &file)).unwrap_err();
        assert_eq!(err, ApiError::PluginsUnsupported);
        let err = crate::api::block_on(reset_plugin_quota(&client, "q", "1")).unwrap_err();
        assert_eq!(err, ApiError::PluginsUnsupported);
    }

    #[test]
    fn quota_details_read_plan_and_extra_usage() {
        let details = normalize_quota_details(&json!({
            "subscription": {"plan": " Pro ", "tierName": "ignored"},
            "summary": [
                {"key": "spent", "label": "Spent", "value": 1.5, "format": "currency",
                 "currency": "USD"},
                {"key": "req", "label": "Requests", "value": 42, "unit": "req"},
                {"key": "", "label": "No key", "value": 1},
                {"key": "bad", "label": "Bad", "value": "x"}
            ]
        }));
        assert_eq!(details.plan.as_deref(), Some("Pro"));
        assert_eq!(details.extra_usage_status, None);
        assert_eq!(
            details.extra_usage_detail.as_deref(),
            Some("Spent: USD 1.50 · Requests: 42 req")
        );

        let tier = normalize_quota_details(&json!({"subscription": {"tier_name": "Max"},
            "extra_usage": {"is_enabled": false, "detail": "off"}}));
        assert_eq!(tier.plan.as_deref(), Some("Max"));
        assert_eq!(tier.extra_usage_status.as_deref(), Some("Disabled"));
        assert_eq!(tier.extra_usage_detail.as_deref(), Some("off"));

        let top = normalize_quota_details(&json!({"plan": "Team",
            "extraUsage": {"isEnabled": true}}));
        assert_eq!(top.plan.as_deref(), Some("Team"));
        assert_eq!(top.extra_usage_status.as_deref(), Some("Enabled"));

        assert_eq!(
            normalize_quota_details(&json!({"groups": []})),
            QuotaDetails::default()
        );
        assert_eq!(
            normalize_quota_details(&Value::Null),
            QuotaDetails::default()
        );

        // Snapshots carry the details; payloads without them stay backwards compatible.
        let file = AuthFileItem::default();
        let snap = snapshot_from(&file, None, &json!({"plan": "Pro"}));
        assert_eq!(snap.plan.as_deref(), Some("Pro"));
        let legacy: QuotaSnapshot = serde_json::from_value(json!({
            "credential": "a", "auth_index": null, "provider": "p", "plugin_id": null,
            "buckets": [], "fetched_at_ms": 0, "error": null
        }))
        .unwrap();
        assert_eq!(legacy.plan, None);
    }

    #[test]
    fn credentials_carry_recent_request_strip() {
        let files = normalize_credentials(&json!({"files": [{
            "name": "a.json",
            "recent_requests": [
                {"time": "10:00", "success": 3, "failed": 0},
                {"time": "10:10", "success": 0, "failed": 0},
                {"time": "10:20", "success": 1, "failed": "2"},
                false,
                "junk"
            ]
        }, {"name": "b.json"}]}));
        let a = &files[0];
        assert_eq!(a.recent_request_buckets.len(), 4);
        assert_eq!(a.recent_request_buckets[2].failed, 2);
        assert_eq!(a.recent_requests, vec![true, false, false]);
        assert!(files[1].recent_requests.is_empty());
        // Older serialized items without the field still deserialize.
        let mut value = serde_json::to_value(&files[1]).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.remove("recent_requests");
        obj.remove("recent_request_buckets");
        let back: AuthFileItem = serde_json::from_value(value).unwrap();
        assert!(back.recent_requests.is_empty());
    }
}
