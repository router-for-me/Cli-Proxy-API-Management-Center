//! Usage history (`GET /observability/usage/history`), mirroring `usageHistory.ts`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::http::{ApiClient, ApiError, ApiRequest, USAGE_HISTORY_TIMEOUT_MS};
use super::json::{num, record};
use super::types::{
    UsageBucket, UsageGroupBy, UsageGroupSummary, UsageHistoryResult, UsageLatencySeries,
    UsageModelSummary, UsageSeries, UsageSummary, UsageTotals, UsageTypeSeries,
};

/// Fetch usage history. `tz` is an IANA zone name (e.g. `Europe/Berlin`).
pub async fn get_usage_history(
    client: &ApiClient,
    days: u32,
    group_by: UsageGroupBy,
    tz: Option<&str>,
) -> Result<UsageHistoryResult, ApiError> {
    let request = ApiRequest::get("/observability/usage/history")
        .query("days", days)
        .query("group_by", group_by.as_str())
        .query_opt("tz", tz.map(str::trim).filter(|t| !t.is_empty()))
        .timeout(USAGE_HISTORY_TIMEOUT_MS);
    let data = client.send_json(request).await?;
    Ok(normalize_usage_history(&data))
}

/// `{ enabled, summary }`: anything but `enabled: true` means usage history is off.
pub fn normalize_usage_history(data: &Value) -> UsageHistoryResult {
    let raw = record(data);
    let enabled = raw.and_then(|r| r.get("enabled")) == Some(&Value::Bool(true));
    if !enabled {
        return UsageHistoryResult {
            enabled: false,
            summary: None,
        };
    }
    UsageHistoryResult {
        enabled: true,
        summary: raw
            .and_then(|r| r.get("summary"))
            .and_then(normalize_usage_summary),
    }
}

fn num_array(value: Option<&Value>, length: usize) -> Vec<f64> {
    let source = value.and_then(Value::as_array);
    (0..length)
        .map(|i| num(source.and_then(|s| s.get(i))))
        .collect()
}

fn num_map(value: Option<&Value>, length: usize) -> BTreeMap<String, Vec<f64>> {
    value
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), num_array(Some(v), length)))
                .collect()
        })
        .unwrap_or_default()
}

/// Totals; `raw` may be a nested `totals` object or a group with embedded fields.
pub fn normalize_totals(raw: Option<&Map<String, Value>>) -> UsageTotals {
    let get = |key: &str| num(raw.and_then(|r| r.get(key)));
    UsageTotals {
        tokens: get("tokens"),
        uncached_input: get("uncached_input"),
        cache_read: get("cache_read"),
        cache_write: get("cache_write"),
        output: get("output"),
        reasoning: get("reasoning"),
        requests: get("requests"),
        failed: get("failed"),
        sessions: get("sessions"),
        cost: get("cost"),
        cache_savings: get("cache_savings"),
        unpriced_tokens: get("unpriced_tokens"),
    }
}

fn normalize_model(value: &Value) -> Option<UsageModelSummary> {
    let r = value.as_object()?;
    Some(UsageModelSummary {
        model: r
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        tokens: num(r.get("tokens")),
        requests: num(r.get("requests")),
        cost: num(r.get("cost")),
        unpriced: r.get("unpriced") == Some(&Value::Bool(true)),
    })
}

fn normalize_group(group: &Map<String, Value>) -> UsageGroupSummary {
    // The backend embeds the totals struct, so its fields may sit at either level.
    let totals = match group.get("totals").and_then(Value::as_object) {
        Some(nested) => normalize_totals(Some(nested)),
        None => normalize_totals(Some(group)),
    };
    UsageGroupSummary {
        key: group
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        totals,
        share: num(group.get("share")),
        models: group
            .get("models")
            .and_then(Value::as_array)
            .map(|m| m.iter().filter_map(normalize_model).collect())
            .unwrap_or_default(),
    }
}

/// Optional `series.latency`: `{ p50_ms|p50: [..], p95_ms|p95: [..] }`, padded to the bucket
/// count. Absent (or empty) on current backends.
fn normalize_latency(value: Option<&Value>, length: usize) -> Option<UsageLatencySeries> {
    let r = value?.as_object()?;
    let p50 = r.get("p50_ms").or_else(|| r.get("p50"));
    let p95 = r.get("p95_ms").or_else(|| r.get("p95"));
    if p50.is_none() && p95.is_none() {
        return None;
    }
    Some(UsageLatencySeries {
        p50_ms: num_array(p50, length),
        p95_ms: num_array(p95, length),
    })
}

/// Map the backend summary to the UI model (`normalizeUsageSummary`).
pub fn normalize_usage_summary(value: &Value) -> Option<UsageSummary> {
    let raw = value.as_object()?;
    let empty = Map::new();
    let series = raw
        .get("series")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let buckets: Vec<i64> = series
        .get("buckets")
        .and_then(Value::as_array)
        .map(|b| b.iter().map(|v| num(Some(v)) as i64).collect())
        .unwrap_or_default();
    let length = buckets.len();
    let types = series.get("types").and_then(Value::as_object);
    let type_field = |key: &str| num_array(types.and_then(|t| t.get(key)), length);
    Some(UsageSummary {
        from: num(raw.get("from")) as i64,
        to: num(raw.get("to")) as i64,
        group_by: UsageGroupBy::parse(
            raw.get("group_by")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        bucket: if raw.get("bucket").and_then(Value::as_str) == Some("hour") {
            UsageBucket::Hour
        } else {
            UsageBucket::Day
        },
        totals: normalize_totals(raw.get("totals").and_then(Value::as_object)),
        groups: raw
            .get("groups")
            .and_then(Value::as_array)
            .map(|g| {
                g.iter()
                    .filter_map(Value::as_object)
                    .map(normalize_group)
                    .collect()
            })
            .unwrap_or_default(),
        series: UsageSeries {
            groups: num_map(series.get("groups"), length),
            cost: num_map(series.get("cost"), length),
            types: UsageTypeSeries {
                input: type_field("input"),
                cache_read: type_field("cache_read"),
                cache_write: type_field("cache_write"),
                output: type_field("output"),
            },
            requests: num_array(series.get("requests"), length),
            latency: normalize_latency(series.get("latency"), length),
            buckets,
        },
    })
}

/// Total tokens per bucket across all groups (for a stacked-chart total line).
pub fn bucket_token_totals(series: &UsageSeries) -> Vec<f64> {
    let mut totals = vec![0.0; series.buckets.len()];
    for values in series.groups.values() {
        for (slot, v) in totals.iter_mut().zip(values) {
            *slot += v;
        }
    }
    totals
}

/// Success rate in 0..=1, or `None` without requests.
pub fn success_rate(totals: &UsageTotals) -> Option<f64> {
    (totals.requests > 0.0)
        .then(|| ((totals.requests - totals.failed) / totals.requests).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn payload() -> Value {
        json!({
            "enabled": true,
            "summary": {
                "from": 1_700_000_000_000_i64,
                "to": 1_700_172_800_000_i64,
                "group_by": "model",
                "bucket": "day",
                "totals": {"tokens": 300, "uncached_input": 100, "cache_read": 50, "cache_write": 10,
                           "output": 140, "requests": 6, "failed": 1, "cost": 1.25,
                           "cache_savings": 0.1, "unpriced_tokens": 0},
                "groups": [
                    {"key": "gpt-x", "tokens": 200, "requests": 4, "cost": 1.0, "share": 0.66,
                     "models": [{"model": "gpt-x", "tokens": 200, "requests": 4, "cost": 1.0}]},
                    {"key": "claude-y", "totals": {"tokens": 100, "requests": 2, "cost": 0.25},
                     "share": 0.33, "models": [{"model": "claude-y", "unpriced": true}, "bad"]},
                    "not-a-group"
                ],
                "series": {
                    "buckets": [1_700_000_000_000_i64, 1_700_086_400_000_i64],
                    "groups": {"gpt-x": [150, 50], "claude-y": [100]},
                    "cost": {"gpt-x": [0.75, 0.25]},
                    "types": {"input": [1, 2], "cache_read": [3], "output": [5, 6, 7]},
                    "requests": [4, "2"]
                }
            }
        })
    }

    #[test]
    fn normalizes_embedded_and_nested_totals_identically() {
        let result = normalize_usage_history(&payload());
        assert!(result.enabled);
        let s = result.summary.unwrap();
        assert_eq!(s.group_by, UsageGroupBy::Model);
        assert_eq!(s.bucket, UsageBucket::Day);
        assert_eq!(s.groups.len(), 2);
        assert_eq!(s.groups[0].totals.tokens, 200.0, "embedded totals");
        assert_eq!(s.groups[0].totals.requests, 4.0);
        assert_eq!(s.groups[1].totals.tokens, 100.0, "nested totals");
        assert_eq!(s.groups[1].totals.cost, 0.25);
        assert_eq!(s.groups[1].models.len(), 1);
        assert!(s.groups[1].models[0].unpriced);
        assert_eq!(s.totals.cache_savings, 0.1);
    }

    #[test]
    fn pads_series_to_bucket_length() {
        let s = normalize_usage_history(&payload()).summary.unwrap();
        assert_eq!(s.series.buckets.len(), 2);
        assert_eq!(s.series.groups["claude-y"], vec![100.0, 0.0]);
        assert_eq!(s.series.types.cache_read, vec![3.0, 0.0]);
        assert_eq!(s.series.types.cache_write, vec![0.0, 0.0]);
        assert_eq!(
            s.series.types.output,
            vec![5.0, 6.0],
            "extra values dropped"
        );
        assert_eq!(s.series.requests, vec![4.0, 0.0], "strings are not numbers");
        assert!(s.series.latency.is_none());
        assert_eq!(bucket_token_totals(&s.series), vec![250.0, 50.0]);
    }

    #[test]
    fn reads_optional_latency_series() {
        let mut p = payload();
        p["summary"]["series"]["latency"] = json!({"p50_ms": [12.5], "p95": [80, 90, 100]});
        let s = normalize_usage_history(&p).summary.unwrap();
        let latency = s.series.latency.unwrap();
        assert_eq!(latency.p50_ms, vec![12.5, 0.0]);
        assert_eq!(latency.p95_ms, vec![80.0, 90.0]);

        // Serialized summaries without latency still deserialize (serde defaults).
        let roundtrip: UsageLatencySeries =
            serde_json::from_value(json!({"p50_ms": [1.0]})).unwrap();
        assert!(roundtrip.p95_ms.is_empty());
    }

    #[test]
    fn disabled_or_malformed_history() {
        assert_eq!(
            normalize_usage_history(&json!({"enabled": false})).summary,
            None
        );
        assert!(!normalize_usage_history(&json!("nope")).enabled);
        let r = normalize_usage_history(&json!({"enabled": true, "summary": []}));
        assert!(r.enabled && r.summary.is_none());
        let s = normalize_usage_summary(&json!({"group_by": "weird", "bucket": "hour"})).unwrap();
        assert_eq!(s.group_by, UsageGroupBy::Client);
        assert_eq!(s.bucket, UsageBucket::Hour);
        assert!(s.series.buckets.is_empty());
    }

    #[test]
    fn success_rate_handles_zero() {
        assert_eq!(success_rate(&UsageTotals::default()), None);
        let t = UsageTotals {
            requests: 4.0,
            failed: 1.0,
            ..Default::default()
        };
        assert_eq!(success_rate(&t), Some(0.75));
    }
}
