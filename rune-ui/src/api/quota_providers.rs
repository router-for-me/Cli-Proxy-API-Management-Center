//! Built-in quota fetchers and payload normalizers for all non-plugin providers:
//! Antigravity, Claude, Codex, Copilot, Devin, Kimi, Meta, and xAI.
//!
//! Every upstream request is proxied through `POST /v8/management/requests/api-call`, where
//! `$TOKEN$` is substituted server-side from the credential identified by `auth_index`.
//! Credentials downloaded for provider-specific metadata (Antigravity `project_id`, Copilot
//! `refresh_token`, Kimi domain, Meta `dca_token`) are kept strictly request-local and never
//! persisted in snapshots, state, or error messages.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};

use super::http::{ApiClient, ApiError, now_ms};
use super::json::{flag, integer, opt_text, timestamp_ms};
use super::providers::{
    ApiCallResult, api_call_error_message, api_call_with_timeout, download_credential,
};
use super::quotas::{normalize_quota_payload, resolve_quota_plugin};
use super::types::{AuthFileItem, PluginList, QuotaBucket, QuotaSnapshot};

const OPTIONAL_TIMEOUT_MS: u64 = 8_000;
const XAI_HEALTH_TIMEOUT_MS: u64 = 15_000;

/* ------------------------------------------------------------------------------------------ */
/* Provider constants                                                                           */
/* ------------------------------------------------------------------------------------------ */

const ANTIGRAVITY_QUOTA_URLS: &[&str] = &[
    "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:retrieveUserQuotaSummary",
    "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary",
];
const ANTIGRAVITY_CODE_ASSIST_URL: &str =
    "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const ANTIGRAVITY_USER_AGENT: &str =
    "antigravity/hub/2.33.0 (aidev_client; os_type=darwin; arch=arm64; cl=1023160026)";

const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const CLAUDE_USER_AGENT: &str = "claude-cli/2.1.280 (external, cli)";

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_USER_AGENT: &str =
    "codex-tui/0.149.1 (Mac OS 26.5.2; arm64) iTerm.app/3.6.11 (codex-tui; 0.149.1)";

const COPILOT_QUOTA_URL: &str = "https://api.github.com/copilot_internal/user";
const COPILOT_USER_AGENT: &str = "copilot/1.0.114";

const DEVIN_QUOTA_URL: &str =
    "https://server.codeium.com/exa.seat_management_pb.SeatManagementService/GetUserStatus";

const KIMI_USAGE_URL: &str = "https://api.kimi.com/coding/v1/usages";
const KIMI_AI_USAGE_URL: &str = "https://api.kimi.ai/coding/v1/usages";

const META_MUSE_QUOTA_URL: &str = "https://api.meta.ai/muse-code/key";

const XAI_BILLING_WEEKLY_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const XAI_BILLING_MONTHLY_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing";
const XAI_USER_URL: &str = "https://cli-chat-proxy.grok.com/v1/user?include=subscription";
const XAI_SETTINGS_URL: &str = "https://cli-chat-proxy.grok.com/v1/settings";
const XAI_API_ME_URL: &str = "https://api.x.ai/v1/me";
const XAI_API_CHAT_URL: &str = "https://api.x.ai/v1/chat/completions";
const XAI_PAID_HEALTH_MODEL: &str = "grok-4.5";
const XAI_GROK_CLIENT_VERSION: &str = "1.0.70";
const XAI_GROK_USER_AGENT: &str =
    "grok-pager/1.0.70 grok-shell/1.0.70 (macos; aarch64)";

/* ------------------------------------------------------------------------------------------ */
/* Provider resolution                                                                          */
/* ------------------------------------------------------------------------------------------ */

/// Canonical quota provider key for a credential (`resolveAuthProvider`).
pub fn resolve_quota_provider(file: &AuthFileItem) -> String {
    let raw = file
        .provider
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| file.file_type.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or("");
    let key = raw.trim().to_ascii_lowercase().replace('_', "-");
    match key.as_str() {
        "x-ai" | "grok" => "xai".into(),
        "kimi-ai" => "kimi".into(),
        "github-copilot" => "copilot".into(),
        "anthropic" => "claude".into(),
        _ => key,
    }
}

/// Whether `provider` (already normalized via [`resolve_quota_provider`]) has a built-in
/// quota fetcher in the UI.
pub fn is_built_in_quota_provider(provider: &str) -> bool {
    matches!(
        provider,
        "antigravity" | "claude" | "codex" | "copilot" | "devin" | "kimi" | "meta" | "xai"
    )
}

/// Built-in providers win except when Copilot has an explicit host-selected plugin route.
pub fn is_plugin_quota_file(file: &AuthFileItem) -> bool {
    let provider = resolve_quota_provider(file);
    let has_selected_plugin = file
        .quota_plugin_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if provider == "copilot" && has_selected_plugin {
        return true;
    }
    if is_built_in_quota_provider(&provider) {
        return false;
    }
    file.supports_quota || has_selected_plugin
}

/// Whether a credential can be queried for quota right now (either built-in or plugin).
pub fn can_fetch_quota(
    client: &ApiClient,
    file: &AuthFileItem,
    plugins: Option<&PluginList>,
) -> bool {
    if file.auth_index.is_none() {
        return false;
    }
    if is_plugin_quota_file(file) {
        return client.supports_plugins() && resolve_quota_plugin(file, plugins).is_some();
    }
    is_built_in_quota_provider(&resolve_quota_provider(file))
}

/// Fetch fresh quota for any credential, routing to plugin quota or the matching built-in
/// provider fetcher.
pub async fn fetch_credential_quota(
    client: &ApiClient,
    file: &AuthFileItem,
    plugins: Option<&PluginList>,
) -> Result<QuotaSnapshot, ApiError> {
    if file.auth_index.is_none() {
        return Err(ApiError::InvalidInput(
            "This credential has no auth index yet, so its quota cannot be queried.".into(),
        ));
    }
    if is_plugin_quota_file(file) {
        return super::quotas::fetch_plugin_quota(client, file, plugins).await;
    }
    let provider = resolve_quota_provider(file);
    match provider.as_str() {
        "antigravity" => fetch_antigravity_quota(client, file).await,
        "claude" => fetch_claude_quota(client, file).await,
        "codex" => fetch_codex_quota(client, file).await,
        "copilot" => fetch_copilot_quota(client, file).await,
        "devin" => fetch_devin_quota(client, file).await,
        "kimi" => fetch_kimi_quota(client, file).await,
        "meta" => fetch_meta_quota(client, file).await,
        "xai" => fetch_xai_quota(client, file).await,
        _ => Err(ApiError::InvalidInput(
            "Quota is not supported for this provider.".into(),
        )),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Shared helpers                                                                               */
/* ------------------------------------------------------------------------------------------ */

fn headers_from(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn either<'a>(obj: &'a Map<String, Value>, camel: &str, snake: &str) -> Option<&'a Value> {
    obj.get(camel).or_else(|| obj.get(snake))
}

fn number_value(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
        }
        _ => None,
    }
}

fn parse_json_body(result: &ApiCallResult) -> Option<Value> {
    if let Some(body) = &result.body {
        match body {
            Value::String(s) => serde_json::from_str::<Value>(s.trim()).ok(),
            other => Some(other.clone()),
        }
    } else if !result.body_text.trim().is_empty() {
        serde_json::from_str::<Value>(result.body_text.trim()).ok()
    } else {
        None
    }
}

fn base_snapshot(file: &AuthFileItem, provider: &str) -> QuotaSnapshot {
    QuotaSnapshot {
        credential: file.name.clone(),
        auth_index: file.auth_index.clone(),
        provider: provider.to_string(),
        plugin_id: None,
        buckets: Vec::new(),
        fetched_at_ms: now_ms(),
        error: None,
        plan: None,
        extra_usage_status: None,
        extra_usage_detail: None,
    }
}

fn format_currency(amount: f64, currency: &str) -> String {
    let code = currency.trim().to_ascii_uppercase();
    match code.as_str() {
        "" | "USD" => format!("${amount:.2}"),
        "EUR" => format!("€{amount:.2}"),
        "GBP" => format!("£{amount:.2}"),
        _ if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) => {
            format!("{code} {amount:.2}")
        }
        _ => format!("${amount:.2}"),
    }
}

fn title_case_slug(raw: &str) -> String {
    raw.trim()
        .split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn upstream_error(result: &ApiCallResult) -> ApiError {
    ApiError::Http {
        status: result.status_code,
        message: api_call_error_message(result),
        api_code: None,
        body: String::new(),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* 1. Antigravity                                                                               */
/* ------------------------------------------------------------------------------------------ */

fn antigravity_headers() -> BTreeMap<String, String> {
    headers_from(&[
        ("Authorization", "Bearer $TOKEN$"),
        ("Content-Type", "application/json"),
        ("User-Agent", ANTIGRAVITY_USER_AGENT),
    ])
}

fn extract_project_id_from_json(text: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(text.trim()).ok()?;
    let obj = parsed.as_object()?;
    if let Some(id) = opt_text(either(obj, "projectId", "project_id")) {
        return Some(id);
    }
    for nested_key in ["installed", "web"] {
        if let Some(nested) = obj.get(nested_key).and_then(Value::as_object)
            && let Some(id) = opt_text(either(nested, "projectId", "project_id"))
        {
            return Some(id);
        }
    }
    None
}

async fn resolve_antigravity_project_id(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Option<String> {
    if let Some(id) = file.project_id.as_ref().filter(|s| !s.trim().is_empty()) {
        return Some(id.trim().to_string());
    }
    if file.runtime_only || file.name.trim().is_empty() {
        return None;
    }
    let text = download_credential(client, &file.name).await.ok()?;
    extract_project_id_from_json(&text)
}

fn google_accounts_url(value: Option<&Value>) -> Option<String> {
    let raw = opt_text(value)?;
    if !raw.starts_with("https://accounts.google.com/") && raw != "https://accounts.google.com" {
        return None;
    }
    if raw.contains('@') || raw.chars().any(char::is_whitespace) {
        return None;
    }
    Some(raw)
}

fn antigravity_validation_error(result: &ApiCallResult) -> Option<String> {
    if result.status_code != 403 {
        return None;
    }
    let body = parse_json_body(result)?;
    let err = body.get("error")?.as_object()?;
    let details = err.get("details")?.as_array()?;
    let mut required = false;
    let mut url: Option<String> = None;
    for detail in details {
        let Some(d) = detail.as_object() else { continue };
        if opt_text(d.get("reason")).as_deref() == Some("VALIDATION_REQUIRED") {
            required = true;
        }
        if let Some(meta) = d.get("metadata").and_then(Value::as_object)
            && url.is_none()
        {
            url = google_accounts_url(either(meta, "validationUrl", "validation_url"));
        }
    }
    if required || url.is_some() {
        let msg = opt_text(err.get("message"))
            .unwrap_or_else(|| "Account verification required in Google Accounts.".into());
        return Some(match url {
            Some(u) => format!("{msg} ({u})"),
            None => msg,
        });
    }
    None
}

fn antigravity_window_order(window: Option<&str>) -> u8 {
    match window.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "5h" | "five-hour" | "five_hour" => 0,
        "daily" | "day" => 1,
        "weekly" | "week" => 2,
        "monthly" | "month" => 3,
        _ => 4,
    }
}

fn normalize_antigravity_bucket_label(label: &str, window: Option<&str>) -> String {
    let normalized = label
        .trim()
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let stripped = normalized
        .strip_suffix("remaining")
        .map(|s| s.trim_end_matches([' ', '-', ':']).trim())
        .unwrap_or(&normalized);
    match stripped {
        "5 hour limit" | "5-hour limit" | "five hour limit" | "five-hour limit" => {
            return "5-hour limit".into();
        }
        "daily limit" => return "Daily limit".into(),
        "weekly limit" => return "Weekly limit".into(),
        "monthly limit" => return "Monthly limit".into(),
        _ => {}
    }
    if let Some(w) = window {
        match w.trim().to_ascii_lowercase().as_str() {
            "5h" | "five-hour" | "five_hour" => return "5-hour limit".into(),
            "daily" | "day" => return "Daily limit".into(),
            "weekly" | "week" => return "Weekly limit".into(),
            "monthly" | "month" => return "Monthly limit".into(),
            _ => {}
        }
    }
    label.trim().to_string()
}

pub fn parse_antigravity_subscription_plan(payload: &Value) -> Option<String> {
    let root = payload
        .as_object()
        .and_then(|o| o.get("body").and_then(Value::as_object).or(Some(o)))?;
    let paid = either(root, "paidTier", "paid_tier").and_then(Value::as_object);
    let current = either(root, "currentTier", "current_tier").and_then(Value::as_object);
    let tier = paid
        .filter(|t| opt_text(t.get("id")).is_some())
        .or(current)?;
    if let Some(id) = opt_text(tier.get("id")) {
        let mapped = match id.as_str() {
            "free-tier" => Some("Free"),
            "g1-pro-tier" => Some("Pro"),
            "g1-ultra-tier" => Some("Ultra"),
            "g1-ultra-lite-tier" => Some("Ultra Lite"),
            _ => None,
        };
        if let Some(name) = mapped {
            return Some(name.into());
        }
    }
    opt_text(tier.get("name"))
}

pub fn parse_antigravity_buckets(payload: &Value) -> Vec<QuotaBucket> {
    let target = payload
        .as_object()
        .and_then(|o| {
            if o.contains_key("groups") {
                Some(payload)
            } else {
                o.get("body")
            }
        })
        .unwrap_or(payload);
    let mut buckets = normalize_quota_payload(target);
    for b in &mut buckets {
        b.label = normalize_antigravity_bucket_label(&b.label, b.window.as_deref());
    }
    buckets
}

fn sort_antigravity_buckets(buckets: &mut [QuotaBucket]) {
    // Preserve group order while sorting buckets within each group by window order then label.
    let mut group_order: Vec<Option<String>> = Vec::new();
    for b in buckets.iter() {
        if !group_order.contains(&b.group) {
            group_order.push(b.group.clone());
        }
    }
    buckets.sort_by(|a, b| {
        let ga = group_order
            .iter()
            .position(|g| g == &a.group)
            .unwrap_or(usize::MAX);
        let gb = group_order
            .iter()
            .position(|g| g == &b.group)
            .unwrap_or(usize::MAX);
        ga.cmp(&gb)
            .then_with(|| {
                antigravity_window_order(a.window.as_deref())
                    .cmp(&antigravity_window_order(b.window.as_deref()))
            })
            .then_with(|| a.label.cmp(&b.label))
    });
}

async fn fetch_antigravity_subscription(client: &ApiClient, auth_index: &str) -> Option<String> {
    let headers = antigravity_headers();
    let body = r#"{"metadata":{"ideType":"ANTIGRAVITY"}}"#;
    let res = api_call_with_timeout(
        client,
        "POST",
        ANTIGRAVITY_CODE_ASSIST_URL,
        &headers,
        Some(body),
        Some(auth_index),
        None,
        Some(OPTIONAL_TIMEOUT_MS),
    )
    .await
    .ok()?;
    if !(200..300).contains(&res.status_code) {
        return None;
    }
    let payload = parse_json_body(&res)?;
    parse_antigravity_subscription_plan(&payload)
}

async fn fetch_antigravity_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    let project_id = resolve_antigravity_project_id(client, file)
        .await
        .ok_or_else(|| {
            ApiError::InvalidInput("Missing project ID for Antigravity credential.".into())
        })?;
    let req_body = json!({ "project": project_id }).to_string();
    let headers = antigravity_headers();

    let mut collected: Vec<QuotaBucket> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut had_success = false;
    let mut last_error: Option<ApiError> = None;
    let mut validation_msg: Option<String> = None;

    for url in ANTIGRAVITY_QUOTA_URLS {
        match api_call_with_timeout(
            client,
            "POST",
            url,
            &headers,
            Some(&req_body),
            Some(auth_index),
            None,
            None,
        )
        .await
        {
            Ok(result) => {
                if !(200..300).contains(&result.status_code) {
                    if result.status_code == 403 && validation_msg.is_none() {
                        validation_msg = antigravity_validation_error(&result);
                    }
                    last_error = Some(upstream_error(&result));
                    continue;
                }
                had_success = true;
                let Some(payload) = parse_json_body(&result) else {
                    last_error = Some(ApiError::Decode("Empty Antigravity quota response".into()));
                    continue;
                };
                let parsed = parse_antigravity_buckets(&payload);
                if parsed.is_empty() {
                    last_error = Some(ApiError::Decode("No Antigravity quota models returned".into()));
                    continue;
                }
                for bucket in parsed {
                    if seen_ids.insert(bucket.id.clone()) {
                        collected.push(bucket);
                    }
                }
                // Daily hosts may return a partial Claude/GPT-only summary; keep trying until
                // a Gemini pool is present.
                let has_gemini = collected
                    .iter()
                    .any(|b| b.id.to_ascii_lowercase().starts_with("gemini-"));
                if has_gemini {
                    break;
                }
            }
            Err(err) => {
                if err.is_stale() {
                    return Err(err);
                }
                last_error = Some(err);
            }
        }
    }

    if collected.is_empty()
        && let Some(msg) = validation_msg
    {
        return Err(ApiError::Http {
            status: 403,
            message: msg,
            api_code: Some("VALIDATION_REQUIRED".into()),
            body: String::new(),
        });
    }

    if !had_success && collected.is_empty() {
        return Err(last_error
            .unwrap_or_else(|| ApiError::Network("Failed to load Antigravity quota.".into())));
    }

    sort_antigravity_buckets(&mut collected);
    let plan = fetch_antigravity_subscription(client, auth_index).await;

    let mut snap = base_snapshot(file, "antigravity");
    snap.buckets = collected;
    snap.plan = plan;
    Ok(snap)
}

/* ------------------------------------------------------------------------------------------ */
/* 2. Claude                                                                                    */
/* ------------------------------------------------------------------------------------------ */

const CLAUDE_WINDOW_KEYS: &[(&str, &str, &str)] = &[
    ("five_hour", "five-hour", "5-hour limit"),
    ("seven_day", "seven-day", "Weekly limit"),
    (
        "seven_day_oauth_apps",
        "seven-day-oauth-apps",
        "Weekly OAuth apps limit",
    ),
    ("seven_day_opus", "seven-day-opus", "Weekly Opus limit"),
    ("seven_day_sonnet", "seven-day-sonnet", "Weekly Sonnet limit"),
    ("seven_day_cowork", "seven-day-cowork", "Weekly Cowork limit"),
    ("iguana_necktie", "seven-day-fable", "Weekly Fable 5 limit"),
];

fn claude_headers(accept: bool) -> BTreeMap<String, String> {
    let mut h = headers_from(&[
        ("User-Agent", CLAUDE_USER_AGENT),
        ("Authorization", "Bearer $TOKEN$"),
        ("Content-Type", "application/json"),
        ("anthropic-beta", "oauth-2025-04-20"),
    ]);
    if accept {
        h.insert("Accept".into(), "application/json".into());
    }
    h
}

pub fn parse_claude_plan_type(profile: &Value) -> Option<String> {
    let root = profile.as_object()?;
    let org = root.get("organization").and_then(Value::as_object);
    let org_type = org
        .and_then(|o| opt_text(o.get("organization_type")))
        .map(|s| s.to_ascii_lowercase());
    let sub_status = org
        .and_then(|o| opt_text(o.get("subscription_status")))
        .map(|s| s.to_ascii_lowercase());
    if org_type.as_deref() == Some("claude_team") && sub_status.as_deref() == Some("active") {
        return Some("Team".into());
    }

    if let Some(tier) = org
        .and_then(|o| opt_text(either(o, "rateLimitTier", "rate_limit_tier")))
        .map(|s| s.to_ascii_lowercase())
    {
        if tier.ends_with("claude_max_20x") {
            return Some("Max 20x".into());
        }
        if tier.ends_with("claude_max_5x") {
            return Some("Max 5x".into());
        }
    }

    let account = root.get("account").and_then(Value::as_object)?;
    let has_max = account.get("has_claude_max").and_then(parse_optional_flag);
    if has_max == Some(true) {
        return Some("Max".into());
    }
    let has_pro = account.get("has_claude_pro").and_then(parse_optional_flag);
    if has_pro == Some(true) {
        return Some("Pro".into());
    }
    if has_max == Some(false) && has_pro == Some(false) {
        return Some("Free".into());
    }
    None
}

fn parse_optional_flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|v| v != 0.0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "y" | "on" => Some(true),
            "false" | "0" | "no" | "n" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn is_dollar_window(obj: &Map<String, Value>) -> bool {
    number_value(obj.get("limit_dollars")).is_some()
        || number_value(obj.get("used_dollars")).is_some()
        || number_value(obj.get("remaining_dollars")).is_some()
}

fn has_all_dollar_window_keys(obj: &Map<String, Value>) -> bool {
    [
        "limit_dollars",
        "used_dollars",
        "remaining_dollars",
        "utilization",
        "resets_at",
    ]
    .iter()
    .all(|k| obj.contains_key(*k))
}

fn find_claude_fable_limit(root: &Map<String, Value>) -> Option<(f64, Option<String>)> {
    let limits = root.get("limits")?.as_array()?;
    let mut active_match: Option<(f64, Option<String>)> = None;
    let mut first_match: Option<(f64, Option<String>)> = None;
    for limit in limits {
        let Some(obj) = limit.as_object() else { continue };
        let kind = opt_text(obj.get("kind")).map(|s| s.to_ascii_lowercase());
        if kind.as_deref() != Some("weekly_scoped") {
            continue;
        }
        let model_name = obj
            .get("scope")
            .and_then(Value::as_object)
            .and_then(|s| s.get("model"))
            .and_then(Value::as_object)
            .and_then(|m| opt_text(m.get("display_name")))
            .map(|s| s.to_ascii_lowercase());
        if !matches!(model_name.as_deref(), Some("fable" | "fable 5")) {
            continue;
        }
        let Some(percent) = number_value(obj.get("percent")) else {
            continue;
        };
        let resets_at = opt_text(obj.get("resets_at"));
        if obj.get("is_active") == Some(&Value::Bool(true)) {
            active_match = Some((percent, resets_at));
            break;
        }
        if first_match.is_none() {
            first_match = Some((percent, resets_at));
        }
    }
    active_match.or(first_match)
}

pub fn parse_claude_usage(
    payload: &Value,
    file: &AuthFileItem,
    plan: Option<String>,
) -> Option<QuotaSnapshot> {
    let root = payload.as_object()?;

    // Collect full dollar-denominated balance objects.
    let mut dollar_keys: HashSet<String> = HashSet::new();
    let mut dollar_buckets: Vec<QuotaBucket> = Vec::new();
    for (key, value) in root {
        if matches!(key.as_str(), "five_hour" | "seven_day" | "extra_usage") {
            continue;
        }
        let Some(obj) = value.as_object() else { continue };
        if !has_all_dollar_window_keys(obj) {
            continue;
        }
        dollar_keys.insert(key.clone());
        let limit = number_value(obj.get("limit_dollars"));
        let used = number_value(obj.get("used_dollars"));
        let rem = number_value(obj.get("remaining_dollars"));
        let util = number_value(obj.get("utilization"));
        let remaining_fraction = if let Some(u) = util {
            (1.0 - u / 100.0).clamp(0.0, 1.0)
        } else if let (Some(r), Some(l)) = (rem, limit) {
            if l > 0.0 {
                (r / l).clamp(0.0, 1.0)
            } else {
                0.0
            }
        } else {
            1.0
        };
        let status_text = match (rem, used, limit) {
            (Some(r), _, Some(l)) => Some(format!("${r:.2} / ${l:.2} remaining")),
            (Some(r), _, None) => Some(format!("${r:.2} remaining")),
            (None, Some(u), Some(l)) => Some(format!("${u:.2} / ${l:.2} used")),
            _ => None,
        };
        let reset_time = opt_text(obj.get("resets_at"));
        let reset_at_ms = reset_time
            .as_ref()
            .and_then(|t| timestamp_ms(Some(&Value::String(t.clone()))));
        let label = if key == "iguana_necktie" {
            "Cloud Session Credits".into()
        } else {
            title_case_slug(key)
        };
        dollar_buckets.push(QuotaBucket {
            id: format!("dollar-{key}"),
            label,
            group: None,
            window: None,
            remaining_fraction,
            reset_time,
            reset_at_ms,
            status_text,
            reset_label: None,
        });
    }

    let has_known_shape = ["five_hour", "seven_day", "extra_usage", "limits"]
        .iter()
        .any(|k| root.contains_key(*k))
        || root.values().any(|v| {
            v.as_object()
                .is_some_and(|o| o.contains_key("utilization") && o.contains_key("resets_at"))
        })
        || !dollar_buckets.is_empty();
    if !has_known_shape {
        return None;
    }

    let fable_limit = find_claude_fable_limit(root);
    let mut buckets: Vec<QuotaBucket> = Vec::new();

    for (key, id, label) in CLAUDE_WINDOW_KEYS {
        let Some(obj) = root.get(*key).and_then(Value::as_object) else {
            continue;
        };
        if !obj.contains_key("utilization") {
            continue;
        }
        let is_credit_pool = *key == "iguana_necktie" && is_dollar_window(obj);
        if is_credit_pool && dollar_keys.contains("iguana_necktie") {
            continue;
        }
        if *key == "iguana_necktie" && fable_limit.is_some() && !is_credit_pool {
            continue;
        }
        let Some(used_pct) = number_value(obj.get("utilization")) else {
            continue;
        };
        let reset_time = opt_text(obj.get("resets_at"));
        let reset_at_ms = reset_time
            .as_ref()
            .and_then(|t| timestamp_ms(Some(&Value::String(t.clone()))));
        let bucket_label = if is_credit_pool {
            "Cloud Session Credits".to_string()
        } else {
            (*label).to_string()
        };
        buckets.push(QuotaBucket {
            id: (*id).to_string(),
            label: bucket_label,
            group: None,
            window: Some((*id).to_string()),
            remaining_fraction: (1.0 - used_pct / 100.0).clamp(0.0, 1.0),
            reset_time,
            reset_at_ms,
            status_text: None,
            reset_label: None,
        });
    }

    if let Some((used_pct, reset_time)) = fable_limit {
        let reset_at_ms = reset_time
            .as_ref()
            .and_then(|t| timestamp_ms(Some(&Value::String(t.clone()))));
        buckets.push(QuotaBucket {
            id: "seven-day-fable".into(),
            label: "Weekly Fable 5 limit".into(),
            group: None,
            window: Some("seven-day-fable".into()),
            remaining_fraction: (1.0 - used_pct / 100.0).clamp(0.0, 1.0),
            reset_time,
            reset_at_ms,
            status_text: None,
            reset_label: None,
        });
    }

    buckets.extend(dollar_buckets);

    let (extra_status, extra_detail) = if let Some(extra) =
        root.get("extra_usage").and_then(Value::as_object)
    {
        let user_disabled = extra.get("user_disabled") == Some(&Value::Bool(true))
            || opt_text(extra.get("disabled_reason")).as_deref() == Some("user_disabled");
        let spend_limit_reached = extra.get("spend_limit_reached") == Some(&Value::Bool(true));
        let status = if user_disabled || extra.get("is_enabled") == Some(&Value::Bool(false)) {
            Some("Disabled".into())
        } else if extra.get("is_enabled") == Some(&Value::Bool(true)) {
            Some(if spend_limit_reached {
                "Exhausted".into()
            } else {
                "Enabled".into()
            })
        } else {
            None
        };
        let currency = opt_text(extra.get("currency")).unwrap_or_else(|| "USD".into());
        // Extra-usage credits are reported in minor units (cents).
        let spent = number_value(extra.get("used_credits"))
            .map(|c| format_currency(c / 100.0, &currency))
            .unwrap_or_else(|| "--".into());
        let limit = number_value(extra.get("monthly_limit"))
            .map(|c| format_currency(c / 100.0, &currency))
            .unwrap_or_else(|| "--".into());
        let mut detail = format!("Spent {spent} / Limit {limit}");
        if let Some(util) = number_value(extra.get("utilization")) {
            detail.push_str(&format!(" ({util:.0}%)"));
        }
        (status, Some(detail))
    } else {
        (None, None)
    };

    let mut snap = base_snapshot(file, "claude");
    snap.buckets = buckets;
    snap.plan = plan;
    snap.extra_usage_status = extra_status;
    snap.extra_usage_detail = extra_detail;
    Some(snap)
}

async fn fetch_claude_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    let usage_res = api_call_with_timeout(
        client,
        "GET",
        CLAUDE_USAGE_URL,
        &claude_headers(true),
        None,
        Some(auth_index),
        None,
        None,
    )
    .await?;
    if !(200..300).contains(&usage_res.status_code) {
        return Err(upstream_error(&usage_res));
    }
    let payload = parse_json_body(&usage_res)
        .ok_or_else(|| ApiError::Decode("Empty Claude usage response.".into()))?;

    let plan = match api_call_with_timeout(
        client,
        "GET",
        CLAUDE_PROFILE_URL,
        &claude_headers(false),
        None,
        Some(auth_index),
        None,
        Some(OPTIONAL_TIMEOUT_MS),
    )
    .await
    {
        Ok(res) if (200..300).contains(&res.status_code) => {
            parse_json_body(&res).and_then(|v| parse_claude_plan_type(&v))
        }
        Err(err) if err.is_stale() => return Err(err),
        _ => None,
    };

    parse_claude_usage(&payload, file, plan)
        .ok_or_else(|| ApiError::Decode("Claude usage response contained no quota windows.".into()))
}

/* ------------------------------------------------------------------------------------------ */
/* 3. Codex                                                                                     */
/* ------------------------------------------------------------------------------------------ */

const FIVE_HOUR_SECONDS: i64 = 18_000;
const WEEK_SECONDS: i64 = 604_800;
const MIN_MONTH_SECONDS: i64 = 28 * 86_400;
const MAX_MONTH_SECONDS: i64 = 31 * 86_400;

fn codex_headers(file: &AuthFileItem) -> BTreeMap<String, String> {
    let mut h = headers_from(&[
        ("Authorization", "Bearer $TOKEN$"),
        ("Content-Type", "application/json"),
        ("User-Agent", CODEX_USER_AGENT),
    ]);
    if let Some(account_id) = file
        .chatgpt_account_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        h.insert("Chatgpt-Account-Id".into(), account_id.trim().to_string());
    }
    h
}

fn format_codex_plan(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "free" => "Free".into(),
        "plus" => "Plus".into(),
        "pro" => "Pro".into(),
        "team" => "Team".into(),
        "enterprise" => "Enterprise".into(),
        "edu" => "Edu".into(),
        "go" => "Go".into(),
        _ => title_case_slug(raw),
    }
}

fn codex_window_seconds(window: &Map<String, Value>) -> Option<i64> {
    integer(either(window, "limitWindowSeconds", "limit_window_seconds"))
}

fn is_codex_monthly(window: &Map<String, Value>) -> bool {
    codex_window_seconds(window)
        .is_some_and(|s| (MIN_MONTH_SECONDS..=MAX_MONTH_SECONDS).contains(&s))
}

fn classify_codex_windows<'a>(
    limit_info: &'a Map<String, Value>,
) -> (Option<&'a Map<String, Value>>, Option<&'a Map<String, Value>>) {
    let primary = either(limit_info, "primaryWindow", "primary_window").and_then(Value::as_object);
    let secondary =
        either(limit_info, "secondaryWindow", "secondary_window").and_then(Value::as_object);
    let mut five_hour: Option<&Map<String, Value>> = None;
    let mut secondary_slot: Option<&Map<String, Value>> = None;

    for win in [primary, secondary].into_iter().flatten() {
        let secs = codex_window_seconds(win);
        if secs == Some(FIVE_HOUR_SECONDS) && five_hour.is_none() {
            five_hour = Some(win);
        } else if (secs == Some(WEEK_SECONDS) || is_codex_monthly(win))
            && secondary_slot.is_none()
        {
            secondary_slot = Some(win);
        }
    }

    if five_hour.is_none() {
        five_hour = primary.filter(|p| {
            secondary_slot.is_none_or(|s| !std::ptr::eq(*p, s))
        });
    }
    if secondary_slot.is_none() {
        secondary_slot = secondary.filter(|s| {
            five_hour.is_none_or(|f| !std::ptr::eq(*s, f))
        });
    }
    (five_hour, secondary_slot)
}

fn build_codex_bucket(
    id: &str,
    label: &str,
    window: &Map<String, Value>,
    limit_reached: bool,
    allowed: Option<bool>,
    now: i64,
) -> Option<QuotaBucket> {
    let reset_at_ms = timestamp_ms(either(window, "resetAt", "reset_at")).or_else(|| {
        number_value(either(window, "resetAfterSeconds", "reset_after_seconds"))
            .filter(|s| *s > 0.0)
            .map(|s| now + (s * 1000.0) as i64)
    });
    let used_raw = number_value(either(window, "usedPercent", "used_percent"));
    let is_reached = limit_reached || allowed == Some(false);
    let used_pct = used_raw.or_else(|| (is_reached && reset_at_ms.is_some()).then_some(100.0))?;
    Some(QuotaBucket {
        id: id.to_string(),
        label: label.to_string(),
        group: None,
        window: Some(id.to_string()),
        remaining_fraction: (1.0 - used_pct / 100.0).clamp(0.0, 1.0),
        reset_time: None,
        reset_at_ms,
        status_text: None,
        reset_label: None,
    })
}

pub fn parse_codex_usage(payload: &Value, file: &AuthFileItem, now: i64) -> Option<QuotaSnapshot> {
    let root = payload.as_object()?;
    let mut buckets = Vec::new();

    if let Some(rl) = either(root, "rateLimit", "rate_limit").and_then(Value::as_object) {
        let reached = flag(either(rl, "limitReached", "limit_reached"));
        let allowed = rl.get("allowed").and_then(Value::as_bool);
        let (five_h, sec) = classify_codex_windows(rl);
        if let Some(w) = five_h
            && let Some(b) = build_codex_bucket("five-hour", "5-hour limit", w, reached, allowed, now)
        {
            buckets.push(b);
        }
        if let Some(w) = sec {
            let (id, label) = if is_codex_monthly(w) {
                ("monthly", "Monthly limit")
            } else {
                ("weekly", "Weekly limit")
            };
            if let Some(b) = build_codex_bucket(id, label, w, reached, allowed, now) {
                buckets.push(b);
            }
        }
    }

    if let Some(cr) =
        either(root, "codeReviewRateLimit", "code_review_rate_limit").and_then(Value::as_object)
    {
        let reached = flag(either(cr, "limitReached", "limit_reached"));
        let allowed = cr.get("allowed").and_then(Value::as_bool);
        let (five_h, sec) = classify_codex_windows(cr);
        if let Some(w) = five_h
            && let Some(b) = build_codex_bucket(
                "code-review-five-hour",
                "Code review 5-hour limit",
                w,
                reached,
                allowed,
                now,
            )
        {
            buckets.push(b);
        }
        if let Some(w) = sec {
            let (id, label) = if is_codex_monthly(w) {
                ("code-review-monthly", "Code review monthly limit")
            } else {
                ("code-review-weekly", "Code review weekly limit")
            };
            if let Some(b) = build_codex_bucket(id, label, w, reached, allowed, now) {
                buckets.push(b);
            }
        }
    }

    if let Some(additional) =
        either(root, "additionalRateLimits", "additional_rate_limits").and_then(Value::as_array)
    {
        for (idx, item) in additional.iter().enumerate() {
            let Some(obj) = item.as_object() else { continue };
            let Some(rl) = either(obj, "rateLimit", "rate_limit").and_then(Value::as_object) else {
                continue;
            };
            let name = opt_text(either(obj, "limitName", "limit_name"))
                .or_else(|| opt_text(either(obj, "meteredFeature", "metered_feature")))
                .unwrap_or_else(|| format!("Additional {}", idx + 1));
            let reached = flag(either(rl, "limitReached", "limit_reached"));
            let allowed = rl.get("allowed").and_then(Value::as_bool);
            let (five_h, sec) = classify_codex_windows(rl);
            if let Some(w) = five_h
                && let Some(b) = build_codex_bucket(
                    &format!("add-{idx}-5h"),
                    &format!("{name} 5-hour limit"),
                    w,
                    reached,
                    allowed,
                    now,
                )
            {
                buckets.push(b);
            }
            if let Some(w) = sec {
                let suffix = if is_codex_monthly(w) {
                    "monthly limit"
                } else {
                    "weekly limit"
                };
                if let Some(b) = build_codex_bucket(
                    &format!("add-{idx}-sec"),
                    &format!("{name} {suffix}"),
                    w,
                    reached,
                    allowed,
                    now,
                ) {
                    buckets.push(b);
                }
            }
        }
    }

    let plan = opt_text(either(root, "planType", "plan_type"))
        .or_else(|| file.plan_type.clone())
        .map(|p| format_codex_plan(&p));

    let (extra_status, extra_detail) = if let Some(credits) =
        root.get("credits").and_then(Value::as_object)
    {
        if credits.get("unlimited") == Some(&Value::Bool(true)) {
            (Some("Enabled".into()), Some("Unlimited credits".into()))
        } else if let Some(bal) = number_value(credits.get("balance")).filter(|v| *v >= 0.0) {
            (Some("Enabled".into()), Some(format!("Credits: {bal:.2}")))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    if buckets.is_empty() && plan.is_none() && extra_detail.is_none() {
        return None;
    }

    let mut snap = base_snapshot(file, "codex");
    snap.buckets = buckets;
    snap.plan = plan;
    snap.extra_usage_status = extra_status;
    snap.extra_usage_detail = extra_detail;
    Some(snap)
}

async fn fetch_codex_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    let res = api_call_with_timeout(
        client,
        "GET",
        CODEX_USAGE_URL,
        &codex_headers(file),
        None,
        Some(auth_index),
        None,
        None,
    )
    .await?;
    if !(200..300).contains(&res.status_code) {
        return Err(upstream_error(&res));
    }
    let payload = parse_json_body(&res)
        .ok_or_else(|| ApiError::Decode("Empty Codex usage response.".into()))?;
    parse_codex_usage(&payload, file, now_ms())
        .ok_or_else(|| ApiError::Decode("Codex usage response contained no quota windows.".into()))
}

/* ------------------------------------------------------------------------------------------ */
/* 4. Copilot                                                                                   */
/* ------------------------------------------------------------------------------------------ */

pub fn parse_copilot_quota(payload: &Value, file: &AuthFileItem) -> Option<QuotaSnapshot> {
    let snapshots = payload.get("quota_snapshots")?.as_object()?;
    let premium = snapshots.get("premium_interactions")?.as_object()?;
    let bucket = if premium.get("unlimited") == Some(&Value::Bool(true)) {
        QuotaBucket {
            id: "premium-interactions".into(),
            label: "Premium interactions".into(),
            group: None,
            window: Some("monthly".into()),
            remaining_fraction: 1.0,
            reset_time: None,
            reset_at_ms: None,
            status_text: Some("Unlimited".into()),
            reset_label: None,
        }
    } else {
        let pct = number_value(premium.get("percent_remaining"))
            .filter(|v| (0.0..=100.0).contains(v))?;
        let rem = number_value(premium.get("quota_remaining")).filter(|v| *v >= 0.0);
        let ent = number_value(premium.get("entitlement")).filter(|v| *v >= 0.0);
        let status_text = match (rem, ent) {
            (Some(r), Some(e)) => Some(format!("{r:.0} / {e:.0} ({pct:.0}% remaining)")),
            _ => None,
        };
        QuotaBucket {
            id: "premium-interactions".into(),
            label: "Premium interactions".into(),
            group: None,
            window: Some("monthly".into()),
            remaining_fraction: (pct / 100.0).clamp(0.0, 1.0),
            reset_time: None,
            reset_at_ms: None,
            status_text,
            reset_label: None,
        }
    };
    let mut snap = base_snapshot(file, "copilot");
    snap.buckets = vec![bucket];
    Some(snap)
}

async fn fetch_copilot_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let unavailable = || ApiError::InvalidInput("Copilot quota unavailable.".into());
    let auth_index = file.auth_index.as_deref().ok_or_else(unavailable)?;
    if file.runtime_only || file.name.trim().is_empty() {
        return Err(unavailable());
    }
    let text = download_credential(client, &file.name).await.map_err(|e| {
        if e.is_stale() {
            e
        } else {
            unavailable()
        }
    })?;
    let cred: Value = serde_json::from_str(text.trim()).map_err(|_| unavailable())?;
    let obj = cred.as_object().ok_or_else(unavailable)?;
    if opt_text(obj.get("type")).as_deref() != Some("copilot") {
        return Err(unavailable());
    }
    let token = opt_text(obj.get("refresh_token")).ok_or_else(unavailable)?;
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
    {
        return Err(unavailable());
    }
    let headers = headers_from(&[
        ("Authorization", &format!("Bearer {token}")),
        ("User-Agent", COPILOT_USER_AGENT),
        ("Accept", "application/json"),
    ]);
    let res = api_call_with_timeout(
        client,
        "GET",
        COPILOT_QUOTA_URL,
        &headers,
        None,
        Some(auth_index),
        None,
        None,
    )
    .await
    .map_err(|e| if e.is_stale() { e } else { unavailable() })?;
    if !(200..300).contains(&res.status_code) {
        return Err(unavailable());
    }
    let payload = parse_json_body(&res).ok_or_else(unavailable)?;
    parse_copilot_quota(&payload, file).ok_or_else(unavailable)
}

/* ------------------------------------------------------------------------------------------ */
/* 5. Devin                                                                                     */
/* ------------------------------------------------------------------------------------------ */

pub fn parse_devin_quota(payload: &Value, file: &AuthFileItem) -> Option<QuotaSnapshot> {
    let plan_status = payload
        .get("userStatus")
        .and_then(Value::as_object)
        .and_then(|u| u.get("planStatus"))
        .and_then(Value::as_object)?;
    let plan = plan_status
        .get("planInfo")
        .and_then(Value::as_object)
        .and_then(|p| opt_text(p.get("planName")));

    let mut buckets = Vec::new();
    for (id, label, pct_key, reset_key) in [
        (
            "daily",
            "Daily limit",
            "dailyQuotaRemainingPercent",
            "dailyQuotaResetAtUnix",
        ),
        (
            "weekly",
            "Weekly limit",
            "weeklyQuotaRemainingPercent",
            "weeklyQuotaResetAtUnix",
        ),
    ] {
        let pct = number_value(plan_status.get(pct_key)).filter(|v| (0.0..=100.0).contains(v));
        let reset_at_ms = integer(plan_status.get(reset_key))
            .filter(|s| *s > 0)
            .map(|s| s * 1000);
        if pct.is_none() && reset_at_ms.is_none() {
            continue;
        }
        buckets.push(QuotaBucket {
            id: id.into(),
            label: label.into(),
            group: None,
            window: Some(id.into()),
            remaining_fraction: pct.map(|p| (p / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0),
            reset_time: None,
            reset_at_ms,
            status_text: pct.is_none().then(|| "Unknown".into()),
            reset_label: None,
        });
    }
    if buckets.is_empty() {
        return None;
    }
    let mut snap = base_snapshot(file, "devin");
    snap.buckets = buckets;
    snap.plan = plan;
    Some(snap)
}

async fn fetch_devin_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    let headers = headers_from(&[
        ("Content-Type", "application/json"),
        ("Connect-Protocol-Version", "1"),
    ]);
    let body = json!({
        "metadata": {
            "ideName": "chisel",
            "ideVersion": "3000.10.21",
            "apiKey": "$TOKEN$",
            "locale": "en",
            "os": "darwin",
            "extensionVersion": "3000.10.21",
            "clientName": "chisel",
        }
    })
    .to_string();
    let res = api_call_with_timeout(
        client,
        "POST",
        DEVIN_QUOTA_URL,
        &headers,
        Some(&body),
        Some(auth_index),
        None,
        None,
    )
    .await?;
    if !(200..300).contains(&res.status_code) {
        return Err(upstream_error(&res));
    }
    let payload = parse_json_body(&res)
        .ok_or_else(|| ApiError::Decode("Empty Devin quota response.".into()))?;
    parse_devin_quota(&payload, file)
        .ok_or_else(|| ApiError::Decode("No Devin quota data returned.".into()))
}

/* ------------------------------------------------------------------------------------------ */
/* 6. Kimi                                                                                      */
/* ------------------------------------------------------------------------------------------ */

fn kimi_domain_from_value(raw: &str) -> Option<&'static str> {
    let d = raw.trim().to_ascii_lowercase();
    if matches!(d.as_str(), "ai" | "kimi-ai" | "kimi.ai") || d.ends_with(".kimi.ai") {
        Some("ai")
    } else if matches!(d.as_str(), "com" | "kimi" | "kimi.com") || d.ends_with(".kimi.com") {
        Some("com")
    } else {
        None
    }
}

fn kimi_domain_from_base_url(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host = without_scheme
        .split(['/', ':', '?'])
        .next()?
        .to_ascii_lowercase();
    if host == "kimi.ai" || host.ends_with(".kimi.ai") {
        Some("ai")
    } else if host == "kimi.com" || host.ends_with(".kimi.com") {
        Some("com")
    } else {
        None
    }
}

/// Choose between the two allowlisted Kimi usage endpoints (never uses arbitrary URLs).
pub fn parse_kimi_quota_url(cred_text: &str, file: &AuthFileItem) -> Option<&'static str> {
    let parsed: Value = serde_json::from_str(cred_text.trim()).ok()?;
    let cred = parsed.as_object()?;
    let explicit_domain = opt_text(cred.get("domain"))
        .map(|d| kimi_domain_from_value(&d).unwrap_or("com"));
    let base_url = if cred.contains_key("base_url") {
        opt_text(cred.get("base_url"))
    } else {
        opt_text(cred.get("base-url"))
    };
    let provider_hint = file
        .provider
        .as_deref()
        .or(file.file_type.as_deref())
        .unwrap_or("")
        .trim()
        .replace('_', "-");
    let domain = explicit_domain
        .or_else(|| base_url.as_deref().and_then(kimi_domain_from_base_url))
        .or_else(|| opt_text(cred.get("type")).as_deref().and_then(kimi_domain_from_value))
        .or_else(|| kimi_domain_from_value(&provider_hint))
        .unwrap_or_else(|| {
            let name_lower = file.name.to_ascii_lowercase();
            if name_lower.contains("kimi-ai") || name_lower.contains("kimi.ai") {
                "ai"
            } else {
                "com"
            }
        });
    Some(if domain == "ai" {
        KIMI_AI_USAGE_URL
    } else {
        KIMI_USAGE_URL
    })
}

fn kimi_reset_at_ms(obj: &Map<String, Value>, now: i64) -> Option<i64> {
    for key in ["reset_at", "resetAt", "reset_time", "resetTime"] {
        if let Some(ms) = timestamp_ms(obj.get(key)) {
            return Some(ms);
        }
    }
    for key in ["reset_in", "resetIn", "ttl"] {
        if let Some(secs) = integer(obj.get(key)).filter(|s| *s > 0) {
            return Some(now + secs * 1000);
        }
    }
    None
}

fn kimi_duration_label(duration: i64, raw_unit: Option<&str>) -> String {
    let unit = raw_unit
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let unit = unit.strip_prefix("TIME_UNIT_").unwrap_or(&unit);
    let token = match unit {
        "SECOND" | "SECONDS" => format!("{duration}s"),
        "HOUR" | "HOURS" => format!("{duration}h"),
        "DAY" | "DAYS" => format!("{duration}d"),
        "WEEK" | "WEEKS" => format!("{duration}w"),
        _ => {
            if duration % 60 == 0 {
                format!("{}h", duration / 60)
            } else {
                format!("{duration}m")
            }
        }
    };
    format!("{token} limit")
}

fn kimi_bucket_from_obj(
    id: &str,
    obj: &Map<String, Value>,
    fallback_label: String,
    now: i64,
) -> Option<QuotaBucket> {
    let limit = integer(obj.get("limit"));
    let mut used = integer(obj.get("used"));
    if used.is_none()
        && let (Some(rem), Some(lim)) = (integer(obj.get("remaining")), limit)
    {
        used = Some(lim - rem);
    }
    if used.is_none() && limit.is_none() {
        return None;
    }
    let u = used.unwrap_or(0).max(0);
    let l = limit.unwrap_or(0).max(0);
    let rem = (l - u).max(0);
    let remaining_fraction = if l > 0 {
        (rem as f64 / l as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let status_text = (l > 0).then(|| format!("{rem} / {l} remaining"));
    let label = opt_text(obj.get("name"))
        .or_else(|| opt_text(obj.get("title")))
        .unwrap_or(fallback_label);
    Some(QuotaBucket {
        id: id.to_string(),
        label,
        group: None,
        window: Some(id.to_string()),
        remaining_fraction,
        reset_time: None,
        reset_at_ms: kimi_reset_at_ms(obj, now),
        status_text,
        reset_label: None,
    })
}

pub fn parse_kimi_usage(
    payload: &Value,
    file: &AuthFileItem,
    plan: Option<String>,
    now: i64,
) -> Option<QuotaSnapshot> {
    let root = payload.as_object()?;
    let mut buckets = Vec::new();

    if let Some(limits) = root.get("limits").and_then(Value::as_array) {
        for (idx, item) in limits.iter().enumerate() {
            let Some(item_obj) = item.as_object() else {
                continue;
            };
            let detail = item_obj
                .get("detail")
                .and_then(Value::as_object)
                .unwrap_or(item_obj);
            let window = item_obj.get("window").and_then(Value::as_object);
            let fallback = ["name", "title", "scope"]
                .iter()
                .find_map(|k| opt_text(item_obj.get(*k)).or_else(|| opt_text(detail.get(*k))))
                .or_else(|| {
                    let dur = window
                        .and_then(|w| integer(w.get("duration")))
                        .or_else(|| integer(item_obj.get("duration")))
                        .or_else(|| integer(detail.get("duration")))
                        .filter(|d| *d > 0)?;
                    let unit = window
                        .and_then(|w| opt_text(w.get("timeUnit")))
                        .or_else(|| opt_text(item_obj.get("timeUnit")))
                        .or_else(|| opt_text(detail.get("timeUnit")));
                    Some(kimi_duration_label(dur, unit.as_deref()))
                })
                .unwrap_or_else(|| format!("Limit {}", idx + 1));
            if let Some(b) = kimi_bucket_from_obj(&format!("limit-{idx}"), detail, fallback, now) {
                buckets.push(b);
            }
        }
    }

    if let Some(usage) = root.get("usage").and_then(Value::as_object)
        && let Some(b) = kimi_bucket_from_obj("summary", usage, "Weekly limit".into(), now)
    {
        buckets.push(b);
    }

    if let Some(monthly) = root
        .get("usages")
        .and_then(Value::as_object)
        .and_then(|u| u.get("limit_month_total"))
        .and_then(Value::as_object)
        && let Some(ratio) = number_value(monthly.get("used_ratio"))
    {
        buckets.push(QuotaBucket {
            id: "monthly".into(),
            label: "Monthly limit".into(),
            group: None,
            window: Some("monthly".into()),
            remaining_fraction: (1.0 - ratio).clamp(0.0, 1.0),
            reset_time: opt_text(monthly.get("reset_time")),
            reset_at_ms: kimi_reset_at_ms(monthly, now),
            status_text: None,
            reset_label: None,
        });
    }

    if buckets.is_empty() {
        return None;
    }

    let mut snap = base_snapshot(file, "kimi");
    snap.buckets = buckets;
    snap.plan = plan;
    Some(snap)
}

pub fn parse_kimi_plan_name(payload: &Value) -> Option<String> {
    let obj = payload.as_object()?;
    opt_text(obj.get("user_id"))?;
    opt_text(obj.get("user_level_name"))
}

async fn fetch_kimi_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    let usage_url = if !file.runtime_only && !file.name.trim().is_empty() {
        let text = download_credential(client, &file.name).await?;
        parse_kimi_quota_url(&text, file)
            .ok_or_else(|| ApiError::InvalidInput("Invalid Kimi credential.".into()))?
    } else if file
        .provider
        .as_deref()
        .or(file.file_type.as_deref())
        .is_some_and(|p| p.to_ascii_lowercase().contains("kimi-ai"))
    {
        KIMI_AI_USAGE_URL
    } else {
        KIMI_USAGE_URL
    };

    let res = api_call_with_timeout(
        client,
        "GET",
        usage_url,
        &headers_from(&[("Authorization", "Bearer $TOKEN$")]),
        None,
        Some(auth_index),
        None,
        None,
    )
    .await?;
    if !(200..300).contains(&res.status_code) {
        return Err(upstream_error(&res));
    }
    let payload = parse_json_body(&res)
        .ok_or_else(|| ApiError::Decode("Empty Kimi quota response.".into()))?;

    let me_url = usage_url.replace("/usages", "/me");
    let plan = match api_call_with_timeout(
        client,
        "GET",
        &me_url,
        &headers_from(&[
            ("Authorization", "Bearer $TOKEN$"),
            ("Accept", "application/json"),
        ]),
        None,
        Some(auth_index),
        None,
        Some(OPTIONAL_TIMEOUT_MS),
    )
    .await
    {
        Ok(r) if (200..300).contains(&r.status_code) => {
            parse_json_body(&r).and_then(|v| parse_kimi_plan_name(&v))
        }
        Err(err) if err.is_stale() => return Err(err),
        _ => None,
    };

    parse_kimi_usage(&payload, file, plan, now_ms())
        .ok_or_else(|| ApiError::Decode("Kimi usage response contained no quota data.".into()))
}

/* ------------------------------------------------------------------------------------------ */
/* 7. Meta                                                                                      */
/* ------------------------------------------------------------------------------------------ */

fn meta_window_label(id: &str, duration_mins: Option<f64>) -> String {
    if id == "weekly" {
        return "Weekly limit".into();
    }
    if let Some(mins) = duration_mins.filter(|m| *m > 0.0) {
        let m = mins.round() as i64;
        if m >= 60 && m % 60 == 0 {
            return format!("{}-hour limit", m / 60);
        }
        return format!("{m}-minute limit");
    }
    "Rolling window".into()
}

/// Extract only quota fields; never retain the source object (it may carry `api_key` or PII).
pub fn parse_meta_quota(payload: &Value, file: &AuthFileItem) -> Option<QuotaSnapshot> {
    let root = payload.as_object()?;
    let usage = root.get("subs_usage").and_then(Value::as_object);
    let plan = opt_text(root.get("subs_tier_name"))
        .or_else(|| usage.and_then(|u| opt_text(u.get("tier"))));

    let mut buckets = Vec::new();
    if let Some(u) = usage {
        for (id, include_dur) in [("window", true), ("weekly", false)] {
            let Some(w) = u.get(id).and_then(Value::as_object) else {
                continue;
            };
            let used = number_value(w.get("used_percent")).map(|p| p.clamp(0.0, 100.0));
            let reset_at_ms = timestamp_ms(w.get("resets_at"));
            let dur = include_dur
                .then(|| number_value(w.get("window_duration_mins")).filter(|v| *v > 0.0))
                .flatten();
            if used.is_none() && reset_at_ms.is_none() {
                continue;
            }
            buckets.push(QuotaBucket {
                id: id.into(),
                label: meta_window_label(id, dur),
                group: None,
                window: Some(id.into()),
                remaining_fraction: used
                    .map(|p| (1.0 - p / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(1.0),
                reset_time: None,
                reset_at_ms,
                status_text: used.is_none().then(|| "No usage yet".into()),
                reset_label: None,
            });
        }
    }

    let mut snap = base_snapshot(file, "meta");
    snap.buckets = buckets;
    snap.plan = plan;
    if let Some(active) = root.get("is_subs_active").and_then(Value::as_bool) {
        snap.extra_usage_status = Some(if active {
            "Active".into()
        } else {
            "Inactive".into()
        });
    }
    Some(snap)
}

async fn fetch_meta_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    if file.runtime_only || file.name.trim().is_empty() {
        return Err(ApiError::InvalidInput(
            "Meta credential file is not downloadable.".into(),
        ));
    }
    let text = download_credential(client, &file.name).await.map_err(|e| {
        if e.is_stale() {
            e
        } else {
            ApiError::Network("Failed to read Meta credential.".into())
        }
    })?;
    let parsed: Value = serde_json::from_str(text.trim())
        .map_err(|_| ApiError::InvalidInput("Invalid Meta credential.".into()))?;
    let dca_token = parsed
        .as_object()
        .and_then(|o| opt_text(o.get("dca_token")))
        .filter(|t| t.starts_with("dca:") && t.len() > 4 && !t.chars().any(char::is_whitespace))
        .ok_or_else(|| {
            ApiError::InvalidInput("Meta credential is missing a valid dca_token.".into())
        })?;

    let headers = headers_from(&[
        ("Accept", "application/json"),
        ("Content-Type", "application/json"),
        ("Authorization", &format!("Bearer {dca_token}")),
        ("x-api-version", "1.0.0"),
    ]);
    let res = api_call_with_timeout(
        client,
        "POST",
        META_MUSE_QUOTA_URL,
        &headers,
        Some("{}"),
        Some(auth_index),
        None,
        None,
    )
    .await
    .map_err(|e| {
        if e.is_stale() {
            e
        } else {
            ApiError::Network("Meta quota request failed.".into())
        }
    })?;

    // Never include upstream error body: Meta's endpoint can echo api_key / PII.
    if !(200..300).contains(&res.status_code) {
        return Err(ApiError::Http {
            status: res.status_code,
            message: format!("Meta quota request failed (HTTP {}).", res.status_code),
            api_code: None,
            body: String::new(),
        });
    }
    let payload = parse_json_body(&res)
        .ok_or_else(|| ApiError::Decode("Invalid Meta quota response.".into()))?;
    parse_meta_quota(&payload, file)
        .ok_or_else(|| ApiError::Decode("Invalid Meta quota response.".into()))
}

/* ------------------------------------------------------------------------------------------ */
/* 8. xAI                                                                                       */
/* ------------------------------------------------------------------------------------------ */

fn xai_headers(file: &AuthFileItem) -> BTreeMap<String, String> {
    let mut h = headers_from(&[
        ("Authorization", "Bearer $TOKEN$"),
        ("x-xai-token-auth", "xai-grok-cli"),
        ("x-grok-client-version", XAI_GROK_CLIENT_VERSION),
        ("accept", "*/*"),
        ("user-agent", XAI_GROK_USER_AGENT),
    ]);
    if let Some(uid) = file.user_id.as_deref().filter(|s| !s.trim().is_empty()) {
        h.insert("x-userid".into(), uid.trim().to_string());
    }
    h
}

fn xai_cents(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Object(o) => number_value(o.get("val")),
        other => number_value(Some(other)),
    }
}

#[derive(Debug, Default)]
struct XaiBillingParsed {
    period_type: &'static str,
    usage_percent: Option<f64>,
    reset_at_ms: Option<i64>,
    products: Vec<(String, f64)>,
    monthly_limit_cents: Option<f64>,
    used_cents: Option<f64>,
    on_demand_cap_cents: Option<f64>,
    on_demand_used_cents: Option<f64>,
    prepaid_cents: Option<f64>,
}

fn parse_xai_billing_config(payload: &Value) -> Option<XaiBillingParsed> {
    let config = payload.get("config").and_then(Value::as_object)?;
    let current = either(config, "currentPeriod", "current_period").and_then(Value::as_object);
    let raw_type = current
        .and_then(|c| opt_text(c.get("type")))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let period_type_raw = if raw_type.contains("weekly") {
        "weekly"
    } else if raw_type.contains("monthly") {
        "monthly"
    } else {
        "unknown"
    };

    let credit_pct = number_value(either(config, "creditUsagePercent", "credit_usage_percent"));
    let period_end = current
        .and_then(|c| opt_text(c.get("end")))
        .or_else(|| opt_text(either(config, "billingPeriodEnd", "billing_period_end")));
    let billing_end = opt_text(either(config, "billingPeriodEnd", "billing_period_end"));

    let mut products = Vec::new();
    if let Some(arr) = either(config, "productUsage", "product_usage").and_then(Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let Some(o) = item.as_object() else { continue };
            let name = opt_text(o.get("product")).unwrap_or_else(|| format!("Product {}", idx + 1));
            if let Some(pct) = number_value(either(o, "usagePercent", "usage_percent")) {
                products.push((name, pct));
            }
        }
    }

    let monthly_limit_cents = xai_cents(either(config, "monthlyLimit", "monthly_limit"));
    let used_cents = xai_cents(config.get("used"));
    let on_demand_cap_cents = xai_cents(either(config, "onDemandCap", "on_demand_cap"));
    let explicit_od_used = xai_cents(either(config, "onDemandUsed", "on_demand_used"));
    let prepaid_cents = xai_cents(either(config, "prepaidBalance", "prepaid_balance"));
    let included_used = match (used_cents, monthly_limit_cents) {
        (Some(u), Some(l)) if l > 0.0 => Some(u.min(l)),
        (Some(u), _) => Some(u),
        _ => None,
    };
    let on_demand_used_cents = explicit_od_used.or_else(|| match (used_cents, monthly_limit_cents) {
        (Some(u), Some(l)) => Some((u - l).max(0.0)),
        _ => None,
    });
    let monthly_pct = match (included_used, monthly_limit_cents) {
        (Some(u), Some(l)) if l > 0.0 => Some((u / l) * 100.0),
        _ => None,
    };

    let has_weekly =
        credit_pct.is_some() || period_type_raw == "weekly" || !products.is_empty();
    let has_monthly = monthly_limit_cents.is_some()
        || used_cents.is_some()
        || (!has_weekly && (on_demand_cap_cents.is_some() || billing_end.is_some()));

    if !has_weekly && !has_monthly {
        return None;
    }

    let period_type = if has_weekly {
        if period_type_raw == "unknown" {
            "weekly"
        } else {
            period_type_raw
        }
    } else {
        "monthly"
    };
    let end_str = if has_weekly { period_end } else { billing_end };
    Some(XaiBillingParsed {
        period_type,
        usage_percent: if has_weekly { credit_pct } else { monthly_pct },
        reset_at_ms: end_str
            .as_ref()
            .and_then(|t| timestamp_ms(Some(&Value::String(t.clone())))),
        products,
        monthly_limit_cents,
        used_cents,
        on_demand_cap_cents,
        on_demand_used_cents,
        prepaid_cents,
    })
}

pub fn parse_xai_billing(
    weekly_payload: Option<&Value>,
    monthly_payload: Option<&Value>,
    file: &AuthFileItem,
    plan: Option<String>,
) -> Option<QuotaSnapshot> {
    let primary = weekly_payload.and_then(parse_xai_billing_config);
    let fallback = monthly_payload.and_then(parse_xai_billing_config);
    let merged = match (primary, fallback) {
        (None, None) => return None,
        (Some(p), None) => p,
        (None, Some(f)) => f,
        (Some(p), Some(f)) => {
            let use_primary_period = p.period_type != "unknown" || f.period_type == "unknown";
            XaiBillingParsed {
                period_type: if use_primary_period {
                    p.period_type
                } else {
                    f.period_type
                },
                usage_percent: if use_primary_period {
                    p.usage_percent
                } else {
                    f.usage_percent
                },
                reset_at_ms: if use_primary_period {
                    p.reset_at_ms
                } else {
                    f.reset_at_ms
                },
                products: if !p.products.is_empty() {
                    p.products
                } else {
                    f.products
                },
                monthly_limit_cents: p.monthly_limit_cents.or(f.monthly_limit_cents),
                used_cents: p.used_cents.or(f.used_cents),
                on_demand_cap_cents: p.on_demand_cap_cents.or(f.on_demand_cap_cents),
                on_demand_used_cents: p.on_demand_used_cents.or(f.on_demand_used_cents),
                prepaid_cents: p.prepaid_cents.or(f.prepaid_cents),
            }
        }
    };

    let mut buckets = Vec::new();
    if let Some(pct) = merged.usage_percent {
        let label = match merged.period_type {
            "monthly" => "Monthly limit",
            _ => "Weekly limit",
        };
        buckets.push(QuotaBucket {
            id: merged.period_type.into(),
            label: label.into(),
            group: None,
            window: Some(merged.period_type.into()),
            remaining_fraction: (1.0 - pct / 100.0).clamp(0.0, 1.0),
            reset_time: None,
            reset_at_ms: merged.reset_at_ms,
            status_text: None,
            reset_label: None,
        });
    }
    for (idx, (name, pct)) in merged.products.into_iter().enumerate() {
        buckets.push(QuotaBucket {
            id: format!("product-{idx}"),
            label: name,
            group: None,
            window: None,
            remaining_fraction: (1.0 - pct / 100.0).clamp(0.0, 1.0),
            reset_time: None,
            reset_at_ms: merged.reset_at_ms,
            status_text: None,
            reset_label: None,
        });
    }

    let mut details = Vec::new();
    if let (Some(u), Some(l)) = (merged.used_cents, merged.monthly_limit_cents) {
        details.push(format!("Spent ${:.2} / ${:.2}", u / 100.0, l / 100.0));
    } else if let Some(u) = merged.used_cents {
        details.push(format!("Spent ${:.2}", u / 100.0));
    }
    if let (Some(u), Some(c)) = (merged.on_demand_used_cents, merged.on_demand_cap_cents) {
        details.push(format!("On-demand ${:.2} / ${:.2}", u / 100.0, c / 100.0));
    }
    if let Some(bal) = merged.prepaid_cents {
        details.push(format!("Prepaid ${:.2}", bal / 100.0));
    }

    let mut snap = base_snapshot(file, "xai");
    snap.buckets = buckets;
    snap.plan = plan;
    if !details.is_empty() {
        snap.extra_usage_detail = Some(details.join(" · "));
    }
    Some(snap)
}

async fn fetch_xai_paid_health(
    client: &ApiClient,
    file: &AuthFileItem,
    auth_index: &str,
) -> Result<QuotaSnapshot, ApiError> {
    let chat_headers = headers_from(&[
        ("Authorization", "Bearer $TOKEN$"),
        ("accept", "application/json"),
        ("Content-Type", "application/json"),
    ]);
    let chat_body = json!({
        "model": XAI_PAID_HEALTH_MODEL,
        "messages": [{ "role": "user", "content": "ping" }],
        "max_tokens": 1,
        "stream": false,
    })
    .to_string();
    let chat = api_call_with_timeout(
        client,
        "POST",
        XAI_API_CHAT_URL,
        &chat_headers,
        Some(&chat_body),
        Some(auth_index),
        None,
        Some(XAI_HEALTH_TIMEOUT_MS),
    )
    .await?;
    if !(200..300).contains(&chat.status_code) {
        return Err(upstream_error(&chat));
    }
    // Optional profile check (never fails health).
    let _ = api_call_with_timeout(
        client,
        "GET",
        XAI_API_ME_URL,
        &headers_from(&[
            ("Authorization", "Bearer $TOKEN$"),
            ("accept", "application/json"),
        ]),
        None,
        Some(auth_index),
        None,
        Some(XAI_HEALTH_TIMEOUT_MS),
    )
    .await;

    let mut snap = base_snapshot(file, "xai");
    snap.plan = Some("Paid".into());
    snap.buckets = vec![QuotaBucket {
        id: "paid-health".into(),
        label: "API health".into(),
        group: None,
        window: None,
        remaining_fraction: 1.0,
        reset_time: None,
        reset_at_ms: None,
        status_text: Some("Chat OK".into()),
        reset_label: None,
    }];
    Ok(snap)
}

async fn fetch_xai_subscription_plan(client: &ApiClient, auth_index: &str) -> Option<String> {
    let headers = headers_from(&[
        ("Authorization", "Bearer $TOKEN$"),
        ("x-xai-token-auth", "xai-grok-cli"),
        ("x-grok-client-version", XAI_GROK_CLIENT_VERSION),
        ("accept", "*/*"),
        ("user-agent", XAI_GROK_USER_AGENT),
    ]);
    let settings = api_call_with_timeout(
        client,
        "GET",
        XAI_SETTINGS_URL,
        &headers,
        None,
        Some(auth_index),
        None,
        Some(OPTIONAL_TIMEOUT_MS),
    )
    .await
    .ok()
    .filter(|r| (200..300).contains(&r.status_code))
    .and_then(|r| parse_json_body(&r));
    if let Some(display) = settings.as_ref().and_then(Value::as_object).and_then(|o| {
        opt_text(either(
            o,
            "subscriptionTierDisplay",
            "subscription_tier_display",
        ))
    }) {
        return Some(display);
    }
    let user = api_call_with_timeout(
        client,
        "GET",
        XAI_USER_URL,
        &headers,
        None,
        Some(auth_index),
        None,
        Some(OPTIONAL_TIMEOUT_MS),
    )
    .await
    .ok()
    .filter(|r| (200..300).contains(&r.status_code))
    .and_then(|r| parse_json_body(&r));
    user.as_ref()
        .and_then(Value::as_object)
        .and_then(|o| opt_text(either(o, "subscriptionTier", "subscription_tier")))
}

async fn fetch_xai_quota(
    client: &ApiClient,
    file: &AuthFileItem,
) -> Result<QuotaSnapshot, ApiError> {
    let auth_index = file
        .auth_index
        .as_deref()
        .ok_or_else(|| ApiError::InvalidInput("Missing auth index.".into()))?;
    let is_paid = file.using_api
        && file
            .prefix
            .as_deref()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("paid"));
    if is_paid {
        return fetch_xai_paid_health(client, file, auth_index).await;
    }

    let headers = xai_headers(file);
    let weekly_res = api_call_with_timeout(
        client,
        "GET",
        XAI_BILLING_WEEKLY_URL,
        &headers,
        None,
        Some(auth_index),
        None,
        None,
    )
    .await;
    if let Err(err) = &weekly_res
        && err.is_stale()
    {
        return Err(err.clone());
    }
    let monthly_res = api_call_with_timeout(
        client,
        "GET",
        XAI_BILLING_MONTHLY_URL,
        &headers,
        None,
        Some(auth_index),
        None,
        None,
    )
    .await;
    if let Err(err) = &monthly_res
        && err.is_stale()
    {
        return Err(err.clone());
    }

    let mut billing_error: Option<ApiError> = None;
    let weekly_val = match weekly_res {
        Ok(r) if (200..300).contains(&r.status_code) => parse_json_body(&r),
        Ok(r) => {
            billing_error = Some(upstream_error(&r));
            None
        }
        Err(e) => {
            billing_error = Some(e);
            None
        }
    };
    let monthly_val = match monthly_res {
        Ok(r) if (200..300).contains(&r.status_code) => parse_json_body(&r),
        Ok(r) => {
            if billing_error.is_none() {
                billing_error = Some(upstream_error(&r));
            }
            None
        }
        Err(e) => {
            if billing_error.is_none() {
                billing_error = Some(e);
            }
            None
        }
    };

    if let Some(mut snap) =
        parse_xai_billing(weekly_val.as_ref(), monthly_val.as_ref(), file, None)
    {
        snap.plan = fetch_xai_subscription_plan(client, auth_index).await;
        return Ok(snap);
    }

    // Fall back to paid API health check; preserve the original free billing error on failure.
    match fetch_xai_paid_health(client, file, auth_index).await {
        Ok(snap) => Ok(snap),
        Err(e) if e.is_stale() => Err(e),
        Err(_) => Err(billing_error
            .unwrap_or_else(|| ApiError::Decode("No xAI quota data returned.".into()))),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Tests                                                                                        */
/* ------------------------------------------------------------------------------------------ */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::PluginEntry;

    fn file_for(provider: &str) -> AuthFileItem {
        AuthFileItem {
            name: format!("{provider}-test@example.com.json"),
            auth_index: Some("1".into()),
            provider: Some(provider.into()),
            file_type: Some(provider.into()),
            ..Default::default()
        }
    }

    #[test]
    fn provider_resolution_and_built_in_vs_plugin_routing() {
        assert_eq!(resolve_quota_provider(&file_for("Antigravity")), "antigravity");
        assert_eq!(resolve_quota_provider(&file_for("claude")), "claude");
        assert_eq!(resolve_quota_provider(&file_for("x_ai")), "xai");
        assert_eq!(resolve_quota_provider(&file_for("grok")), "xai");
        assert_eq!(resolve_quota_provider(&file_for("kimi-ai")), "kimi");
        assert_eq!(resolve_quota_provider(&file_for("github_copilot")), "copilot");

        // Built-ins win over plugin even if supports_quota is true (except Copilot with explicit plugin).
        let mut ag = file_for("antigravity");
        ag.supports_quota = true;
        ag.quota_plugin_id = Some("some-plugin".into());
        assert!(!is_plugin_quota_file(&ag));

        let mut copilot_builtin = file_for("copilot");
        copilot_builtin.supports_quota = true;
        assert!(!is_plugin_quota_file(&copilot_builtin));

        let mut copilot_plugin = file_for("copilot");
        copilot_plugin.quota_plugin_id = Some("copilot-plugin".into());
        assert!(is_plugin_quota_file(&copilot_plugin));

        let mut custom = file_for("custom-provider");
        custom.supports_quota = true;
        assert!(is_plugin_quota_file(&custom));

        let client = ApiClient::new("http://localhost:8317", "k");
        assert!(can_fetch_quota(&client, &file_for("antigravity"), None));
        assert!(can_fetch_quota(&client, &file_for("claude"), None));
        assert!(!can_fetch_quota(&client, &file_for("gemini"), None));
        // Plugin-only file requires plugin support.
        let plugins = PluginList {
            plugins: vec![PluginEntry {
                id: "custom-q".into(),
                registered: true,
                supports_quota: true,
                quota_provider: Some("custom-provider".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(!can_fetch_quota(&client, &custom, Some(&plugins)));
    }

    #[test]
    fn parses_antigravity_buckets_labels_and_subscription() {
        let payload = json!({
            "groups": [
                {
                    "displayName": "Gemini models",
                    "buckets": [
                        {
                            "bucketId": "gemini-weekly",
                            "displayName": "Weekly Limit Remaining",
                            "window": "weekly",
                            "remainingFraction": 0.68,
                            "resetTime": "2026-12-03T00:00:00Z"
                        },
                        {
                            "bucketId": "gemini-5h",
                            "displayName": "Five Hour Limit Remaining",
                            "window": "5h",
                            "remainingFraction": 0.91,
                            "resetTime": "2026-11-29T23:00:00Z"
                        }
                    ]
                }
            ]
        });
        let mut buckets = parse_antigravity_buckets(&payload);
        sort_antigravity_buckets(&mut buckets);
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].label, "5-hour limit");
        assert_eq!(buckets[0].remaining_fraction, 0.91);
        assert_eq!(buckets[0].group.as_deref(), Some("Gemini models"));
        assert_eq!(buckets[1].label, "Weekly limit");
        assert_eq!(buckets[1].remaining_fraction, 0.68);

        assert_eq!(
            parse_antigravity_subscription_plan(&json!({
                "currentTier": { "id": "free-tier", "name": "Free" },
                "paidTier": { "id": "g1-pro-tier", "name": "Google One AI Pro" }
            }))
            .as_deref(),
            Some("Pro")
        );
        assert_eq!(
            extract_project_id_from_json(r#"{"installed":{"project_id":"proj-123"}}"#).as_deref(),
            Some("proj-123")
        );
    }

    #[test]
    fn parses_claude_usage_windows_fable_extra_usage_and_profile() {
        let profile = json!({
            "organization": {
                "organization_type": "claude_max",
                "rate_limit_tier": "default_claude_max_20x"
            },
            "account": { "has_claude_max": true, "has_claude_pro": true }
        });
        let plan = parse_claude_plan_type(&profile);
        assert_eq!(plan.as_deref(), Some("Max 20x"));

        let usage = json!({
            "five_hour": { "utilization": 28, "resets_at": "2026-11-29T23:00:00Z" },
            "seven_day": { "utilization": 41, "resets_at": "2026-12-03T00:00:00Z" },
            "iguana_necktie": { "utilization": 5, "resets_at": "2026-12-03T00:00:00Z" },
            "limits": [{
                "kind": "weekly_scoped",
                "is_active": true,
                "percent": 12,
                "resets_at": "2026-12-03T00:00:00Z",
                "scope": { "model": { "display_name": "Fable 5" } }
            }],
            "extra_usage": {
                "is_enabled": true,
                "monthly_limit": 5000,
                "used_credits": 1250,
                "utilization": 25,
                "currency": "USD"
            }
        });
        let snap = parse_claude_usage(&usage, &file_for("claude"), plan).unwrap();
        assert_eq!(snap.plan.as_deref(), Some("Max 20x"));
        assert_eq!(snap.extra_usage_status.as_deref(), Some("Enabled"));
        assert_eq!(
            snap.extra_usage_detail.as_deref(),
            Some("Spent $12.50 / Limit $50.00 (25%)")
        );
        assert_eq!(snap.buckets.len(), 3);
        assert_eq!(snap.buckets[0].label, "5-hour limit");
        assert!((snap.buckets[0].remaining_fraction - 0.72).abs() < 1e-6);
        assert_eq!(snap.buckets[1].label, "Weekly limit");
        assert_eq!(snap.buckets[2].label, "Weekly Fable 5 limit");
        assert!((snap.buckets[2].remaining_fraction - 0.88).abs() < 1e-6);
    }

    #[test]
    fn parses_codex_usage_windows_and_credits() {
        let now = 1_795_980_000_000i64;
        let payload = json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": {
                    "used_percent": 35,
                    "limit_window_seconds": 18000,
                    "reset_after_seconds": 3600
                },
                "secondary_window": {
                    "used_percent": 10,
                    "limit_window_seconds": 604800,
                    "reset_at": 1796500000
                }
            },
            "credits": { "balance": "14.5", "unlimited": false }
        });
        let snap = parse_codex_usage(&payload, &file_for("codex"), now).unwrap();
        assert_eq!(snap.plan.as_deref(), Some("Plus"));
        assert_eq!(snap.extra_usage_detail.as_deref(), Some("Credits: 14.50"));
        assert_eq!(snap.buckets.len(), 2);
        assert_eq!(snap.buckets[0].label, "5-hour limit");
        assert!((snap.buckets[0].remaining_fraction - 0.65).abs() < 1e-6);
        assert_eq!(snap.buckets[0].reset_at_ms, Some(now + 3_600_000));
        assert_eq!(snap.buckets[1].label, "Weekly limit");
        assert_eq!(snap.buckets[1].reset_at_ms, Some(1_796_500_000_000));
    }

    #[test]
    fn parses_copilot_devin_kimi_meta_and_xai_payloads() {
        let now = 1_795_980_000_000i64;

        let copilot = parse_copilot_quota(
            &json!({
                "quota_snapshots": {
                    "premium_interactions": {
                        "percent_remaining": 84.0,
                        "quota_remaining": 42,
                        "entitlement": 50,
                        "unlimited": false
                    }
                }
            }),
            &file_for("copilot"),
        )
        .unwrap();
        assert_eq!(copilot.buckets.len(), 1);
        assert_eq!(
            copilot.buckets[0].status_text.as_deref(),
            Some("42 / 50 (84% remaining)")
        );

        let devin = parse_devin_quota(
            &json!({
                "userStatus": {
                    "planStatus": {
                        "planInfo": { "planName": "Team" },
                        "dailyQuotaRemainingPercent": 80,
                        "dailyQuotaResetAtUnix": 1796000000,
                        "weeklyQuotaRemainingPercent": 60,
                        "weeklyQuotaResetAtUnix": 1796500000
                    }
                }
            }),
            &file_for("devin"),
        )
        .unwrap();
        assert_eq!(devin.plan.as_deref(), Some("Team"));
        assert_eq!(devin.buckets.len(), 2);
        assert_eq!(devin.buckets[0].label, "Daily limit");
        assert!((devin.buckets[0].remaining_fraction - 0.80).abs() < 1e-6);

        let kimi_file = file_for("kimi");
        assert_eq!(
            parse_kimi_quota_url(r#"{"domain":"kimi.ai"}"#, &kimi_file),
            Some(KIMI_AI_USAGE_URL)
        );
        assert_eq!(
            parse_kimi_quota_url(r#"{"base_url":"https://api.kimi.com/v1"}"#, &kimi_file),
            Some(KIMI_USAGE_URL)
        );
        let kimi = parse_kimi_usage(
            &json!({
                "limits": [{
                    "window": { "duration": 300, "timeUnit": "TIME_UNIT_MINUTE" },
                    "detail": { "limit": 100, "used": 25, "reset_in": 1800 }
                }]
            }),
            &kimi_file,
            Some("Allegretto".into()),
            now,
        )
        .unwrap();
        assert_eq!(kimi.plan.as_deref(), Some("Allegretto"));
        assert_eq!(kimi.buckets[0].label, "5h limit");
        assert_eq!(
            kimi.buckets[0].status_text.as_deref(),
            Some("75 / 100 remaining")
        );

        let meta = parse_meta_quota(
            &json!({
                "api_key": "LLM|do-not-leak",
                "subs_tier_name": "Pro",
                "is_subs_active": true,
                "subs_usage": {
                    "window": { "used_percent": 20, "window_duration_mins": 300, "resets_at": 1796000000 },
                    "weekly": { "used_percent": 50, "resets_at": 1796500000 }
                }
            }),
            &file_for("meta"),
        )
        .unwrap();
        assert_eq!(meta.plan.as_deref(), Some("Pro"));
        assert_eq!(meta.buckets[0].label, "5-hour limit");
        assert!(!serde_json::to_string(&meta).unwrap().contains("do-not-leak"));

        let xai = parse_xai_billing(
            Some(&json!({
                "config": {
                    "currentPeriod": { "type": "weekly", "end": "2026-12-03T00:00:00Z" },
                    "creditUsagePercent": 30
                }
            })),
            Some(&json!({
                "config": {
                    "monthlyLimit": { "val": 2000 },
                    "used": 450
                }
            })),
            &file_for("xai"),
            Some("SuperGrok".into()),
        )
        .unwrap();
        assert_eq!(xai.plan.as_deref(), Some("SuperGrok"));
        assert_eq!(xai.buckets[0].label, "Weekly limit");
        assert!((xai.buckets[0].remaining_fraction - 0.70).abs() < 1e-6);
        assert_eq!(
            xai.extra_usage_detail.as_deref(),
            Some("Spent $4.50 / $20.00")
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn end_to_end_antigravity_and_claude_fetch_via_api_call() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let seen_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let seen_clone = Arc::clone(&seen_urls);

            let server = tokio::spawn(async move {
                // Handle 5 requests:
                // 1) Antigravity daily (partial Claude-only)
                // 2) Antigravity sandbox (adds Gemini)
                // 3) Antigravity loadCodeAssist (Pro tier)
                // 4) Claude usage
                // 5) Claude profile
                for _ in 0..5 {
                    let (mut sock, _) = listener.accept().await.unwrap();
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap();
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let body_json: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                    let target_url = body_json
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    seen_clone.lock().unwrap().push(target_url.clone());

                    let resp_body = if target_url == ANTIGRAVITY_QUOTA_URLS[0] {
                        json!({
                            "status_code": 200,
                            "header": {},
                            "body": json!({
                                "groups": [{
                                    "displayName": "Claude and GPT models",
                                    "buckets": [{
                                        "bucketId": "claude-5h",
                                        "window": "5h",
                                        "remainingFraction": 0.75,
                                        "resetTime": "2026-11-29T23:00:00Z"
                                    }]
                                }]
                            }).to_string()
                        })
                    } else if target_url == ANTIGRAVITY_QUOTA_URLS[1] {
                        json!({
                            "status_code": 200,
                            "header": {},
                            "body": json!({
                                "groups": [{
                                    "displayName": "Gemini models",
                                    "buckets": [{
                                        "bucketId": "gemini-5h",
                                        "window": "5h",
                                        "remainingFraction": 0.92,
                                        "resetTime": "2026-11-29T23:00:00Z"
                                    }]
                                }]
                            }).to_string()
                        })
                    } else if target_url == ANTIGRAVITY_CODE_ASSIST_URL {
                        json!({
                            "status_code": 200,
                            "header": {},
                            "body": json!({
                                "paidTier": { "id": "g1-pro-tier", "name": "Pro" }
                            }).to_string()
                        })
                    } else if target_url == CLAUDE_USAGE_URL {
                        json!({
                            "status_code": 200,
                            "header": {},
                            "body": json!({
                                "five_hour": { "utilization": 15, "resets_at": "2026-11-29T23:00:00Z" },
                                "seven_day": { "utilization": 40, "resets_at": "2026-12-03T00:00:00Z" }
                            }).to_string()
                        })
                    } else if target_url == CLAUDE_PROFILE_URL {
                        json!({
                            "status_code": 200,
                            "header": {},
                            "body": json!({
                                "account": { "has_claude_pro": true, "has_claude_max": false }
                            }).to_string()
                        })
                    } else {
                        json!({ "status_code": 404, "header": {}, "body": "{}" })
                    };

                    let payload = resp_body.to_string();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    sock.write_all(http_resp.as_bytes()).await.unwrap();
                }
            });

            let client = ApiClient::new(&format!("http://{addr}"), "test-mgmt-key");

            let mut ag_file = file_for("antigravity");
            ag_file.project_id = Some("proj-xyz".into());
            let ag_snap = fetch_credential_quota(&client, &ag_file, None)
                .await
                .unwrap();
            assert_eq!(ag_snap.provider, "antigravity");
            assert_eq!(ag_snap.plan.as_deref(), Some("Pro"));
            assert_eq!(ag_snap.buckets.len(), 2);
            assert_eq!(ag_snap.buckets[0].id, "claude-5h");
            assert_eq!(ag_snap.buckets[1].id, "gemini-5h");

            let claude_file = file_for("claude");
            let claude_snap = fetch_credential_quota(&client, &claude_file, None)
                .await
                .unwrap();
            assert_eq!(claude_snap.provider, "claude");
            assert_eq!(claude_snap.plan.as_deref(), Some("Pro"));
            assert_eq!(claude_snap.buckets.len(), 2);
            assert!((claude_snap.buckets[0].remaining_fraction - 0.85).abs() < 1e-6);
            assert!((claude_snap.buckets[1].remaining_fraction - 0.60).abs() < 1e-6);

            server.await.unwrap();
            let urls = seen_urls.lock().unwrap();
            assert_eq!(
                urls.as_slice(),
                &[
                    ANTIGRAVITY_QUOTA_URLS[0],
                    ANTIGRAVITY_QUOTA_URLS[1],
                    ANTIGRAVITY_CODE_ASSIST_URL,
                    CLAUDE_USAGE_URL,
                    CLAUDE_PROFILE_URL,
                ]
            );
        });
    }
}
