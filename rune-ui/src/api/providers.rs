//! Providers: the UI capability table (`features/providers/descriptors.ts`), v8 `api-keys`
//! groups, provider tests through `/requests/api-call`, OAuth login and credential actions.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::http::{
    ApiClient, ApiError, ApiRequest, LONG_OPERATION_TIMEOUT_MS, RequestBody, encode_segment,
};
use super::json::{integer, opt_text, string_list, text};
use super::types::{
    OAuthStart, OAuthStatus, ProviderBrand, ProviderDescriptor, ProviderEntry, ProviderKeyEntry,
    ProviderModel, SheetSize,
};

/* ------------------------------------------------------------------------------------------ */
/* Descriptors                                                                                  */
/* ------------------------------------------------------------------------------------------ */

#[allow(clippy::too_many_arguments)]
const fn d(
    id: ProviderBrand,
    request_scoped_errors: bool,
    name: bool,
    api_key: bool,
    base_url: bool,
    base_url_required: bool,
    proxy_url: bool,
    models: bool,
    headers: bool,
    excluded_models: bool,
    test_model: bool,
    websockets: bool,
    cloak: bool,
    api_key_entries: bool,
    sheet_size: SheetSize,
) -> ProviderDescriptor {
    ProviderDescriptor {
        id,
        supports_name: name,
        supports_api_key: api_key,
        // Every brand supports these three today.
        supports_disabled: true,
        supports_prefix: true,
        supports_priority: true,
        supports_base_url: base_url,
        base_url_required,
        supports_proxy_url: proxy_url,
        supports_models: models,
        supports_headers: headers,
        supports_excluded_models: excluded_models,
        supports_request_scoped_errors: request_scoped_errors,
        supports_test_model: test_model,
        supports_websockets: websockets,
        supports_cloak: cloak,
        supports_api_key_entries: api_key_entries,
        sheet_size,
    }
}

use ProviderBrand as B;
use SheetSize::{Lg, Md};

/// Mirrors `PROVIDER_DESCRIPTORS`. Columns: request-scoped errors, name, api key, base url,
/// base url required, proxy url, models, headers, excluded models, test model, websockets,
/// cloak, api-key entries, sheet size.
pub const PROVIDER_DESCRIPTORS: [ProviderDescriptor; 13] = [
    d(
        B::Gemini,
        true,
        false,
        true,
        true,
        false,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::Interactions,
        true,
        false,
        true,
        true,
        false,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::Codex,
        true,
        false,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        Md,
    ),
    d(
        B::Meta,
        true,
        false,
        true,
        true,
        false,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::Xai,
        true,
        false,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        Md,
    ),
    d(
        B::Claude,
        true,
        false,
        true,
        true,
        false,
        true,
        true,
        true,
        true,
        true,
        false,
        true,
        false,
        Md,
    ),
    d(
        B::Vertex,
        false,
        false,
        true,
        true,
        false,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::OpenaiCompatibility,
        true,
        true,
        false,
        true,
        true,
        false,
        true,
        true,
        false,
        true,
        false,
        false,
        true,
        Lg,
    ),
    d(
        B::ApikeyFun,
        true,
        false,
        true,
        false,
        false,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::FennoAi,
        true,
        false,
        true,
        false,
        false,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::QiniuCloud,
        true,
        false,
        true,
        false,
        false,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::AiCodeMirror,
        true,
        false,
        true,
        false,
        false,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        Md,
    ),
    d(
        B::Kimi,
        true,
        false,
        true,
        false,
        false,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        Md,
    ),
];

/// Display order (`PROVIDER_BRAND_ORDER`).
pub const PROVIDER_BRAND_ORDER: [ProviderBrand; 13] = [
    B::Kimi,
    B::Gemini,
    B::Interactions,
    B::Codex,
    B::Meta,
    B::Xai,
    B::Claude,
    B::Vertex,
    B::OpenaiCompatibility,
    B::ApikeyFun,
    B::FennoAi,
    B::QiniuCloud,
    B::AiCodeMirror,
];

/// v8 `api-keys` families.
pub const PROVIDER_FAMILIES: [&str; 8] = [
    "gemini",
    "interactions",
    "codex",
    "meta",
    "xai",
    "claude",
    "vertex",
    "openai-compatibility",
];

pub fn descriptor(brand: ProviderBrand) -> &'static ProviderDescriptor {
    PROVIDER_DESCRIPTORS
        .iter()
        .find(|d| d.id == brand)
        .expect("every brand has a descriptor")
}

/// Behavior toggles (`getProviderBehaviorCapabilities`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderBehaviorCapabilities {
    pub alpha_search: bool,
    pub disable_codex_cloaking: bool,
    pub rebuild_mid_system_message: bool,
    pub support_prompt_cache_key: bool,
}

pub fn behavior_capabilities(brand: ProviderBrand) -> ProviderBehaviorCapabilities {
    ProviderBehaviorCapabilities {
        alpha_search: brand == B::Codex,
        disable_codex_cloaking: brand == B::Codex,
        rebuild_mid_system_message: brand == B::Claude,
        support_prompt_cache_key: brand == B::OpenaiCompatibility,
    }
}

/// Model capabilities (`getProviderModelCapabilities`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderModelCapabilities {
    pub max_context_length: bool,
    pub is_compat: bool,
    pub configuration_update: bool,
    pub modalities: bool,
}

pub fn model_capabilities(brand: ProviderBrand) -> ProviderModelCapabilities {
    ProviderModelCapabilities {
        max_context_length: brand != B::Vertex,
        is_compat: brand != B::Vertex,
        configuration_update: brand == B::Codex,
        modalities: brand == B::OpenaiCompatibility,
    }
}

impl ProviderBrand {
    pub fn id(self) -> &'static str {
        match self {
            B::Gemini => "gemini",
            B::Interactions => "interactions",
            B::Codex => "codex",
            B::Meta => "meta",
            B::Xai => "xai",
            B::Claude => "claude",
            B::Vertex => "vertex",
            B::OpenaiCompatibility => "openaiCompatibility",
            B::ApikeyFun => "apikeyFun",
            B::FennoAi => "fennoAI",
            B::QiniuCloud => "qiniuCloud",
            B::AiCodeMirror => "aiCodeMirror",
            B::Kimi => "kimi",
        }
    }

    /// Sponsor brands are presets over existing families, recognised by base URL.
    pub fn is_sponsor(self) -> bool {
        matches!(
            self,
            B::ApikeyFun | B::FennoAi | B::QiniuCloud | B::AiCodeMirror | B::Kimi
        )
    }

    /// The single v8 family a native brand is stored in.
    pub fn config_family(self) -> Option<&'static str> {
        match self {
            B::Gemini => Some("gemini"),
            B::Interactions => Some("interactions"),
            B::Codex => Some("codex"),
            B::Meta => Some("meta"),
            B::Xai => Some("xai"),
            B::Claude => Some("claude"),
            B::Vertex => Some("vertex"),
            B::OpenaiCompatibility => Some("openai-compatibility"),
            _ => None,
        }
    }

    /// Families a brand can occupy (sponsors span several protocols).
    pub fn config_families(self) -> &'static [&'static str] {
        match self.config_family() {
            Some("gemini") => &["gemini"],
            Some("interactions") => &["interactions"],
            Some("codex") => &["codex"],
            Some("meta") => &["meta"],
            Some("xai") => &["xai"],
            Some("claude") => &["claude"],
            Some("vertex") => &["vertex"],
            Some(_) => &["openai-compatibility"],
            None => &["openai-compatibility", "claude", "codex", "gemini"],
        }
    }

    pub fn from_family(family: &str) -> Option<Self> {
        PROVIDER_DESCRIPTORS
            .iter()
            .map(|d| d.id)
            .find(|b| b.config_family() == Some(family))
    }
}

/* ------------------------------------------------------------------------------------------ */
/* v8 api-keys groups                                                                           */
/* ------------------------------------------------------------------------------------------ */

const GROUP_FIELDS: [&str; 10] = [
    "name",
    "base-url",
    "prefix",
    "priority",
    "disabled",
    "proxy-url",
    "keys",
    "models",
    "headers",
    "excluded-models",
];
const KEY_FIELDS: [&str; 4] = ["api-key", "priority", "weight", "proxy-url"];

fn normalize_key(value: &Value) -> Option<ProviderKeyEntry> {
    let r = value.as_object()?;
    let extra = r
        .iter()
        .filter(|(k, _)| {
            !KEY_FIELDS.contains(&k.as_str()) && *k != "auth_index" && *k != "auth-index"
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some(ProviderKeyEntry {
        api_key: text(r.get("api-key")),
        priority: integer(r.get("priority")),
        weight: integer(r.get("weight")),
        proxy_url: opt_text(r.get("proxy-url")),
        extra,
    })
}

fn normalize_models(value: Option<&Value>) -> Vec<ProviderModel> {
    value
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|m| match m {
                    Value::String(s) if !s.trim().is_empty() => Some(ProviderModel {
                        name: s.trim().into(),
                        alias: None,
                    }),
                    Value::Object(r) => {
                        let name = text(r.get("name"));
                        (!name.is_empty()).then(|| ProviderModel {
                            name,
                            alias: opt_text(r.get("alias")),
                        })
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The only family whose v8 groups accept a `disabled` field. Every native family rejects it
/// (`expandV8Groups`: "unsupported group field") and is switched off with `*` in
/// `excluded-models` instead (`nativeDisabled.ts`).
pub const OPENAI_COMPATIBILITY_FAMILY: &str = "openai-compatibility";
const DISABLE_ALL: &str = "*";

pub fn is_native_family(family: &str) -> bool {
    family != OPENAI_COMPATIBILITY_FAMILY
}

fn is_disable_all_value(value: &Value) -> bool {
    value.as_str().is_some_and(|s| s.trim() == DISABLE_ALL)
}

/// A native key is off when its effective `excluded-models` contains `*`. A key's own list
/// replaces the group list as a whole (`isNativeKeyDisabled`).
fn native_key_disabled(group_excluded: &[String], key: &ProviderKeyEntry) -> bool {
    match key.extra.get("excluded-models").and_then(Value::as_array) {
        Some(own) => own.iter().any(is_disable_all_value),
        None => group_excluded.iter().any(|m| m.trim() == DISABLE_ALL),
    }
}

/// A native group reads as disabled when every key is off (or, with no keys, when the group
/// rule carries `*`).
fn native_group_disabled(group_excluded: &[String], keys: &[ProviderKeyEntry]) -> bool {
    if keys.is_empty() {
        group_excluded.iter().any(|m| m.trim() == DISABLE_ALL)
    } else {
        keys.iter().all(|k| native_key_disabled(group_excluded, k))
    }
}

/// `withRule`: drop every `*`, then append one when disabling.
fn with_disable_rule(items: &[String], disabled: bool) -> Vec<String> {
    let mut rest: Vec<String> = items
        .iter()
        .filter(|m| m.trim() != DISABLE_ALL)
        .cloned()
        .collect();
    if disabled {
        rest.push(DISABLE_ALL.into());
    }
    rest
}

fn with_disable_rule_values(items: &[Value], disabled: bool) -> Vec<Value> {
    let mut rest: Vec<Value> = items
        .iter()
        .filter(|m| !is_disable_all_value(m))
        .cloned()
        .collect();
    if disabled {
        rest.push(json!(DISABLE_ALL));
    }
    rest
}

/// Normalize one `api-keys.<family>[index]` group.
pub fn normalize_provider_group(
    family: &str,
    group_index: usize,
    value: &Value,
) -> Option<ProviderEntry> {
    let r = value.as_object()?;
    let headers = r
        .get("headers")
        .and_then(Value::as_object)
        .map(|h| {
            h.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let extra = r
        .iter()
        .filter(|(k, _)| {
            !GROUP_FIELDS.contains(&k.as_str()) && *k != "auth_index" && *k != "auth-index"
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let keys: Vec<ProviderKeyEntry> = r
        .get("keys")
        .and_then(Value::as_array)
        .map(|k| k.iter().filter_map(normalize_key).collect())
        .unwrap_or_default();
    let excluded_models = string_list(r.get("excluded-models"));
    let disabled = if is_native_family(family) {
        native_group_disabled(&excluded_models, &keys)
    } else {
        r.get("disabled") == Some(&Value::Bool(true))
    };
    Some(ProviderEntry {
        family: family.to_string(),
        group_index,
        name: text(r.get("name")),
        base_url: opt_text(r.get("base-url")),
        prefix: opt_text(r.get("prefix")),
        priority: integer(r.get("priority")),
        disabled,
        proxy_url: opt_text(r.get("proxy-url")),
        keys,
        models: normalize_models(r.get("models")),
        headers,
        excluded_models,
        extra,
    })
}

/// Every provider group in a v8 config document.
pub fn providers_from_config(raw: &Value) -> Vec<ProviderEntry> {
    PROVIDER_FAMILIES
        .iter()
        .flat_map(|family| {
            super::json::path(raw, &["api-keys", family])
                .and_then(Value::as_array)
                .map(|groups| {
                    groups
                        .iter()
                        .enumerate()
                        .filter_map(|(i, g)| normalize_provider_group(family, i, g))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect()
}

/// Serialize a group back to v8 field names (unknown fields are preserved).
///
/// `keys` is always written: `expandV8Groups` rejects a group without a `keys` list. Native
/// families never get a `disabled` field (HTTP 400 in v8); when `entry.disabled` differs from
/// the state its `excluded-models` lists express, `*` is added to or removed from the group list
/// and from every key that carries its own list (`applyNativeDisabled({ all })`). An unchanged
/// state leaves the lists, including per-key overrides, exactly as they were.
pub fn provider_entry_to_value(entry: &ProviderEntry) -> Value {
    let native = is_native_family(&entry.family);
    let mut excluded_models = entry.excluded_models.clone();
    let mut entry_keys = entry.keys.clone();
    if native && native_group_disabled(&excluded_models, &entry_keys) != entry.disabled {
        excluded_models = with_disable_rule(&excluded_models, entry.disabled);
        for key in &mut entry_keys {
            if let Some(Value::Array(own)) = key.extra.get_mut("excluded-models") {
                *own = with_disable_rule_values(own, entry.disabled);
            }
        }
    }

    let mut out = entry.extra.clone();
    if native {
        // Never round-trip a stray `disabled` through `extra` either.
        out.remove("disabled");
    }
    if !entry.name.is_empty() {
        out.insert("name".into(), json!(entry.name));
    }
    let mut put_opt = |key: &str, value: Option<Value>| {
        if let Some(v) = value {
            out.insert(key.into(), v);
        }
    };
    put_opt("base-url", entry.base_url.as_ref().map(|v| json!(v)));
    put_opt("prefix", entry.prefix.as_ref().map(|v| json!(v)));
    put_opt("priority", entry.priority.map(|v| json!(v)));
    put_opt("proxy-url", entry.proxy_url.as_ref().map(|v| json!(v)));
    if !native && entry.disabled {
        out.insert("disabled".into(), json!(true));
    }
    let keys: Vec<Value> = entry_keys
        .iter()
        .map(|k| {
            let mut key = k.extra.clone();
            key.insert("api-key".into(), json!(k.api_key));
            if let Some(p) = k.priority {
                key.insert("priority".into(), json!(p));
            }
            if let Some(w) = k.weight {
                key.insert("weight".into(), json!(w));
            }
            if let Some(p) = &k.proxy_url {
                key.insert("proxy-url".into(), json!(p));
            }
            Value::Object(key)
        })
        .collect();
    out.insert("keys".into(), Value::Array(keys));
    if !entry.models.is_empty() {
        let models: Vec<Value> = entry
            .models
            .iter()
            .map(|m| match &m.alias {
                Some(alias) => json!({ "name": m.name, "alias": alias }),
                None => json!({ "name": m.name }),
            })
            .collect();
        out.insert("models".into(), Value::Array(models));
    }
    if !entry.headers.is_empty() {
        out.insert("headers".into(), json!(entry.headers));
    }
    if !excluded_models.is_empty() {
        out.insert("excluded-models".into(), json!(excluded_models));
    }
    Value::Object(out)
}

fn check_family(family: &str) -> Result<(), ApiError> {
    if PROVIDER_FAMILIES.contains(&family) {
        Ok(())
    } else {
        Err(ApiError::InvalidInput(format!(
            "unknown provider family: {family}"
        )))
    }
}

/// `GET /config/api-keys/{family}`; an absent list is empty.
pub async fn list_provider_groups(
    client: &ApiClient,
    family: &str,
) -> Result<Vec<Value>, ApiError> {
    check_family(family)?;
    match client.get_json(&format!("/config/api-keys/{family}")).await {
        Ok(Value::Array(groups)) => Ok(groups),
        Ok(Value::Null) => Ok(Vec::new()),
        Ok(_) => Err(ApiError::Conflict("unexpected provider list shape".into())),
        Err(e) if e.is_missing_config_value() => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// `PUT /config/api-keys/{family}` with the complete list.
pub async fn put_provider_groups(
    client: &ApiClient,
    family: &str,
    groups: &[Value],
) -> Result<(), ApiError> {
    check_family(family)?;
    let cleaned: Vec<Value> = groups
        .iter()
        .map(|g| {
            let mut g = g.clone();
            if let Some(o) = g.as_object_mut() {
                o.remove("auth_index");
                o.remove("auth-index");
            }
            g
        })
        .collect();
    client
        .put_json(&format!("/config/api-keys/{family}"), &cleaned)
        .await
        .map(|_| ())
}

/// Next free `family-N` name.
pub fn next_group_name(groups: &[Value], family: &str) -> String {
    let names: Vec<String> = groups.iter().map(|g| text(g.get("name"))).collect();
    let mut n = 1;
    while names.iter().any(|x| *x == format!("{family}-{n}")) {
        n += 1;
    }
    format!("{family}-{n}")
}

/// Append a provider group (read-modify-write guarded against connection switches).
pub async fn add_provider(client: &ApiClient, entry: &ProviderEntry) -> Result<(), ApiError> {
    let guard = client.guard();
    let mut groups = list_provider_groups(client, &entry.family).await?;
    guard.check()?;
    let mut value = provider_entry_to_value(entry);
    if entry.name.is_empty()
        && let Some(o) = value.as_object_mut()
    {
        o.insert(
            "name".into(),
            json!(next_group_name(&groups, &entry.family)),
        );
    }
    groups.push(value);
    put_provider_groups(client, &entry.family, &groups).await
}

/// Replace group `entry.group_index`; fails with a conflict when its name changed meanwhile.
pub async fn update_provider(
    client: &ApiClient,
    expected_name: &str,
    entry: &ProviderEntry,
) -> Result<(), ApiError> {
    let guard = client.guard();
    let mut groups = list_provider_groups(client, &entry.family).await?;
    guard.check()?;
    let slot = groups
        .get_mut(entry.group_index)
        .filter(|g| text(g.get("name")) == expected_name)
        .ok_or_else(|| ApiError::Conflict("the provider changed; refresh and try again".into()))?;
    *slot = provider_entry_to_value(entry);
    put_provider_groups(client, &entry.family, &groups).await
}

pub async fn delete_provider(
    client: &ApiClient,
    family: &str,
    group_index: usize,
    expected_name: &str,
) -> Result<(), ApiError> {
    let guard = client.guard();
    let mut groups = list_provider_groups(client, family).await?;
    guard.check()?;
    if groups.get(group_index).map(|g| text(g.get("name"))) != Some(expected_name.to_string()) {
        return Err(ApiError::Conflict(
            "the provider changed; refresh and try again".into(),
        ));
    }
    groups.remove(group_index);
    put_provider_groups(client, family, &groups).await
}

/* ------------------------------------------------------------------------------------------ */
/* Provider test (api-call)                                                                     */
/* ------------------------------------------------------------------------------------------ */

/// `POST /requests/api-call` response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApiCallResult {
    pub status_code: u16,
    pub header: BTreeMap<String, Vec<String>>,
    pub body_text: String,
    pub body: Option<Value>,
}

/// Proxy an upstream request through the backend (`apiCall.ts`). `$TOKEN$` in a header is
/// replaced server-side by the credential identified by `auth_index`.
pub async fn api_call(
    client: &ApiClient,
    method: &str,
    url: &str,
    headers: &BTreeMap<String, String>,
    data: Option<&str>,
    auth_index: Option<&str>,
    proxy_url: Option<&str>,
) -> Result<ApiCallResult, ApiError> {
    api_call_with_timeout(
        client, method, url, headers, data, auth_index, proxy_url, None,
    )
    .await
}

/// Proxy an upstream request with an optional custom timeout in milliseconds.
#[allow(clippy::too_many_arguments)]
pub async fn api_call_with_timeout(
    client: &ApiClient,
    method: &str,
    url: &str,
    headers: &BTreeMap<String, String>,
    data: Option<&str>,
    auth_index: Option<&str>,
    proxy_url: Option<&str>,
    timeout_ms: Option<u64>,
) -> Result<ApiCallResult, ApiError> {
    let mut payload = Map::new();
    payload.insert("method".into(), json!(method));
    payload.insert("url".into(), json!(url));
    if !headers.is_empty() {
        payload.insert("header".into(), json!(headers));
    }
    if let Some(d) = data {
        payload.insert("data".into(), json!(d));
    }
    if let Some(a) = auth_index.filter(|a| !a.trim().is_empty()) {
        payload.insert("authIndex".into(), json!(a.trim()));
    }
    if let Some(p) = proxy_url.filter(|p| !p.trim().is_empty()) {
        payload.insert("proxy_url".into(), json!(p.trim()));
    }
    let mut req = ApiRequest::post("/requests/api-call").json(&Value::Object(payload))?;
    if let Some(ms) = timeout_ms {
        req = req.timeout(ms);
    }
    let response = client.send_json(req).await?;
    Ok(normalize_api_call(&response))
}

/// Human-readable error message from a non-2xx proxied upstream response (`getApiCallErrorMessage`).
pub fn api_call_error_message(result: &ApiCallResult) -> String {
    let mut message = String::new();
    if let Some(Value::Object(obj)) = &result.body {
        if let Some(err) = obj.get("error") {
            if let Some(err_obj) = err.as_object() {
                if let Some(m) = err_obj.get("message").and_then(Value::as_str) {
                    message = m.trim().to_string();
                }
            } else if let Some(s) = err.as_str() {
                message = s.trim().to_string();
            }
        }
        if message.is_empty()
            && let Some(m) = obj.get("message").and_then(Value::as_str)
        {
            message = m.trim().to_string();
        }
    } else if let Some(Value::String(s)) = &result.body {
        message = s.trim().to_string();
    }
    if message.is_empty() && !result.body_text.trim().is_empty() {
        message = result.body_text.trim().to_string();
    }
    if result.status_code > 0 && !message.is_empty() {
        format!("{} {}", result.status_code, message)
    } else if result.status_code > 0 {
        format!("HTTP {}", result.status_code)
    } else if !message.is_empty() {
        message
    } else {
        "Request failed".into()
    }
}

pub fn normalize_api_call(response: &Value) -> ApiCallResult {
    let status_code = response
        .get("status_code")
        .and_then(Value::as_f64)
        .map(|v| v as u16)
        .unwrap_or(0);
    let header = response
        .get("header")
        .and_then(Value::as_object)
        .map(|h| {
            h.iter()
                .map(|(k, v)| (k.clone(), string_list(Some(v))))
                .collect()
        })
        .unwrap_or_default();
    let (body_text, body) = match response.get("body") {
        None | Some(Value::Null) => (String::new(), None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            let parsed = if trimmed.starts_with('{') || trimmed.starts_with('[') {
                serde_json::from_str(trimmed).ok()
            } else {
                None
            };
            (
                s.clone(),
                parsed.or_else(|| (!s.is_empty()).then(|| json!(s))),
            )
        }
        Some(other) => (other.to_string(), Some(other.clone())),
    };
    ApiCallResult {
        status_code,
        header,
        body_text,
        body,
    }
}

/// `buildV1ModelsEndpoint`: `<base>/v1/models` unless the base already ends in it.
pub fn v1_models_endpoint(base_url: &str) -> String {
    let base = super::http::normalize_api_base(base_url);
    if base.is_empty() {
        return String::new();
    }
    let lower = base.to_ascii_lowercase();
    if lower.ends_with("/v1/models") {
        base
    } else if lower.ends_with("/v1") {
        format!("{base}/models")
    } else {
        format!("{base}/v1/models")
    }
}

/// Gemini model list endpoint (`<base>/v1beta/models`).
pub fn gemini_models_endpoint(base_url: &str) -> String {
    let base = super::http::normalize_api_base(base_url);
    let base = if base.is_empty() {
        "https://generativelanguage.googleapis.com".to_string()
    } else {
        base
    };
    let lower = base.to_ascii_lowercase();
    let cut = lower.find("/v1beta").map(|i| &base[..i]).unwrap_or(&base);
    format!("{cut}/v1beta/models")
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderTestRequest {
    pub family: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub proxy_url: Option<String>,
    /// A credential to authenticate with instead of `api_key` (`Bearer $TOKEN$`).
    pub auth_index: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderTestResult {
    pub ok: bool,
    pub status_code: u16,
    pub models: Vec<String>,
    pub message: String,
}

/// Plan the upstream model-list request for a provider test: (url, headers).
pub fn provider_test_target(req: &ProviderTestRequest) -> (String, BTreeMap<String, String>) {
    let mut headers = req.headers.clone();
    let has_auth =
        |h: &BTreeMap<String, String>, n: &str| h.keys().any(|k| k.eq_ignore_ascii_case(n));
    let key = req.api_key.clone().filter(|k| !k.trim().is_empty());
    match req.family.as_str() {
        "gemini" | "interactions" | "vertex" => {
            if let Some(k) = key.filter(|_| !has_auth(&headers, "x-goog-api-key")) {
                headers.insert("x-goog-api-key".into(), k);
            }
            (gemini_models_endpoint(&req.base_url), headers)
        }
        "claude" => {
            if let Some(k) = key.filter(|_| !has_auth(&headers, "x-api-key")) {
                headers.insert("x-api-key".into(), k);
            }
            if !has_auth(&headers, "anthropic-version") {
                headers.insert("anthropic-version".into(), "2023-06-01".into());
            }
            let base = if req.base_url.trim().is_empty() {
                "https://api.anthropic.com"
            } else {
                &req.base_url
            };
            (v1_models_endpoint(base), headers)
        }
        _ => {
            if !has_auth(&headers, "authorization") {
                if let Some(k) = key {
                    headers.insert("Authorization".into(), format!("Bearer {k}"));
                } else if req.auth_index.is_some() {
                    headers.insert("Authorization".into(), "Bearer $TOKEN$".into());
                }
            }
            (v1_models_endpoint(&req.base_url), headers)
        }
    }
}

/// Model ids from an OpenAI (`data[]`), Gemini (`models[]`) or plain list payload.
pub fn model_ids_from_payload(body: &Value) -> Vec<String> {
    let list = body
        .get("data")
        .or_else(|| body.get("models"))
        .unwrap_or(body);
    let mut ids: Vec<String> = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        let id = match item {
            Value::String(s) => s.trim().to_string(),
            Value::Object(r) => {
                let raw = opt_text(r.get("id"))
                    .or_else(|| opt_text(r.get("name")))
                    .unwrap_or_default();
                raw.trim_start_matches('/')
                    .trim_start_matches("models/")
                    .to_string()
            }
            _ => String::new(),
        };
        if !id.is_empty() && !ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
            ids.push(id);
        }
    }
    ids
}

/// Test a provider by listing its models through the backend.
pub async fn test_provider(
    client: &ApiClient,
    req: &ProviderTestRequest,
) -> Result<ProviderTestResult, ApiError> {
    let (url, headers) = provider_test_target(req);
    if url.is_empty() {
        return Err(ApiError::InvalidInput("invalid base url".into()));
    }
    let result = api_call(
        client,
        "GET",
        &url,
        &headers,
        None,
        req.auth_index.as_deref(),
        req.proxy_url.as_deref(),
    )
    .await?;
    let ok = (200..300).contains(&result.status_code);
    let models = result
        .body
        .as_ref()
        .map(model_ids_from_payload)
        .unwrap_or_default();
    let message = if ok {
        format!("{} models", models.len())
    } else {
        let detail = result
            .body
            .as_ref()
            .and_then(|b| {
                b.get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .and_then(Value::as_str)
                    .or_else(|| b.get("message").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| result.body_text.clone());
        format!("{} {}", result.status_code, detail)
            .trim()
            .to_string()
    };
    Ok(ProviderTestResult {
        ok,
        status_code: result.status_code,
        models,
        message,
    })
}

/* ------------------------------------------------------------------------------------------ */
/* OAuth                                                                                        */
/* ------------------------------------------------------------------------------------------ */

const WEBUI_SUPPORTED: [&str; 5] = ["codex", "claude", "antigravity", "xai", "devin"];

/// `normalizeManagementOAuthProviderKey` + validation + `anthropic` → `claude`.
pub fn oauth_provider_path_key(provider: &str) -> Result<String, ApiError> {
    let mut key = provider.trim().to_ascii_lowercase();
    if key == "muse" {
        key = "meta".into();
    }
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(ApiError::InvalidInput("Invalid OAuth provider".into()));
    }
    Ok(if key == "anthropic" {
        "claude".into()
    } else {
        key
    })
}

/// Start a login. A session proxy is only accepted in a POST body.
pub async fn oauth_start(
    client: &ApiClient,
    provider: &str,
    proxy_url: Option<&str>,
) -> Result<OAuthStart, ApiError> {
    let key = oauth_provider_path_key(provider)?;
    let webui = WEBUI_SUPPORTED.contains(&key.as_str());
    let data = match proxy_url.map(str::trim).filter(|p| !p.is_empty()) {
        Some(proxy) => {
            let mut body = Map::new();
            body.insert("provider".into(), json!(key));
            if webui {
                body.insert("is_webui".into(), json!(true));
            }
            body.insert("proxy_url".into(), json!(proxy));
            client
                .post_json("/oauth/auth-url", &Value::Object(body))
                .await?
        }
        None => {
            let mut req = ApiRequest::get("/oauth/auth-url").query("provider", &key);
            if webui {
                req = req.query("is_webui", true);
            }
            client.send_json(req).await?
        }
    };
    serde_json::from_value(data).map_err(|e| ApiError::Decode(e.to_string()))
}

pub async fn oauth_status(client: &ApiClient, state: &str) -> Result<OAuthStatus, ApiError> {
    let data = client
        .send_json(ApiRequest::get("/oauth/status").query("state", state))
        .await?;
    Ok(match text(data.get("status")).as_str() {
        "ok" => OAuthStatus::Ok,
        "wait" => OAuthStatus::Wait,
        _ => {
            OAuthStatus::Error(opt_text(data.get("error")).unwrap_or_else(|| "OAuth failed".into()))
        }
    })
}

pub async fn oauth_cancel(client: &ApiClient, state: &str) -> Result<bool, ApiError> {
    let data = client
        .send_json(ApiRequest::delete("/oauth/session").query("state", state))
        .await?;
    Ok(data.get("cancelled") == Some(&Value::Bool(true)))
}

/// Submit a pasted redirect URL (`POST /oauth/callback`).
pub async fn oauth_submit_callback(
    client: &ApiClient,
    provider: &str,
    redirect_url: &str,
) -> Result<(), ApiError> {
    let key = oauth_provider_path_key(provider)?;
    client
        .post_json(
            "/oauth/callback",
            &json!({ "provider": key, "redirect_url": redirect_url }),
        )
        .await
        .map(|_| ())
}

/* ------------------------------------------------------------------------------------------ */
/* Credentials                                                                                  */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchFailure {
    pub name: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchResult {
    pub status: String,
    pub count: usize,
    pub files: Vec<String>,
    pub failed: Vec<BatchFailure>,
}

/// Batch upload/delete responses; the single-file success path returns only `{status:"ok"}`.
pub fn normalize_batch(payload: &Value, count_key: &str, requested: &[String]) -> BatchResult {
    let failed: Vec<BatchFailure> = payload
        .get("failed")
        .and_then(Value::as_array)
        .map(|f| {
            f.iter()
                .filter_map(|item| {
                    let r = item.as_object()?;
                    let name = text(r.get("name"));
                    let error = opt_text(r.get("error"))
                        .or_else(|| opt_text(r.get("message")))
                        .unwrap_or_default();
                    (!name.is_empty() || !error.is_empty()).then_some(BatchFailure { name, error })
                })
                .collect()
        })
        .unwrap_or_default();
    let files = string_list(payload.get("files"));
    let count = payload.get(count_key).and_then(Value::as_u64);
    let infer = count.is_none() && failed.is_empty();
    BatchResult {
        status: opt_text(payload.get("status")).unwrap_or_else(|| {
            if failed.is_empty() {
                "ok".into()
            } else {
                "partial".into()
            }
        }),
        count: count
            .map(|c| c as usize)
            .unwrap_or(if infer { requested.len() } else { 0 }),
        files: if !files.is_empty() {
            files
        } else if infer {
            requested.to_vec()
        } else {
            Vec::new()
        },
        failed,
    }
}

/// Upload credential JSON files (`POST /credentials`, multipart field `file`).
pub async fn import_auth_files(
    client: &ApiClient,
    files: &[(String, String)],
) -> Result<BatchResult, ApiError> {
    let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    if files.is_empty() {
        return Ok(BatchResult {
            status: "ok".into(),
            ..Default::default()
        });
    }
    let body = RequestBody::multipart_files("file", files);
    let data = client
        .send_json(ApiRequest::post("/credentials").body(body))
        .await?;
    Ok(normalize_batch(&data, "uploaded", &names))
}

/// Import a Vertex service-account file (`POST /oauth/import?provider=vertex`).
pub async fn import_vertex_credential(
    client: &ApiClient,
    file_name: &str,
    content: &str,
) -> Result<Value, ApiError> {
    let body =
        RequestBody::multipart_files("file", &[(file_name.to_string(), content.to_string())]);
    client
        .send_json(
            ApiRequest::post("/oauth/import")
                .query("provider", "vertex")
                .body(body),
        )
        .await
}

pub async fn delete_credentials(
    client: &ApiClient,
    names: &[String],
) -> Result<BatchResult, ApiError> {
    let names: Vec<String> = names
        .iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        return Ok(BatchResult {
            status: "ok".into(),
            ..Default::default()
        });
    }
    let data = client
        .send_json(ApiRequest::delete("/credentials").json(&json!({ "names": names }))?)
        .await?;
    Ok(normalize_batch(&data, "deleted", &names))
}

/// Enable/disable a credential (`PATCH /credentials/status`).
pub async fn toggle_credential_status(
    client: &ApiClient,
    name: &str,
    disabled: bool,
    auth_index: Option<&str>,
) -> Result<(), ApiError> {
    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    body.insert("disabled".into(), json!(disabled));
    if let Some(a) = auth_index.filter(|a| !a.is_empty()) {
        body.insert("auth_index".into(), json!(a));
    }
    client
        .patch_json("/credentials/status", &Value::Object(body))
        .await
        .map(|_| ())
}

/// `PATCH /credentials/fields` (priority, weight, prefix, note, ...).
pub async fn patch_credential_fields(
    client: &ApiClient,
    name: &str,
    fields: &Map<String, Value>,
) -> Result<(), ApiError> {
    let mut body = fields.clone();
    body.insert("name".into(), json!(name));
    client
        .patch_json("/credentials/fields", &Value::Object(body))
        .await
        .map(|_| ())
}

/// Refresh one credential's tokens. The response may contain tokens and is discarded.
pub async fn refresh_credential(
    client: &ApiClient,
    name: &str,
    auth_index: Option<&str>,
) -> Result<(), ApiError> {
    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    if let Some(a) = auth_index.filter(|a| !a.is_empty()) {
        body.insert("auth_index".into(), json!(a));
    }
    client
        .post_json("/credentials/refresh", &Value::Object(body))
        .await
        .map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshResult {
    pub id: String,
    pub success: bool,
    pub error: Option<String>,
}

/// Validate a `/credentials/refresh` payload (`normalizeAuthFileRefreshResults`): the envelope
/// must say `ok: true`, and only whitelisted result fields are returned.
pub fn normalize_refresh_results(data: &Value) -> Result<Vec<RefreshResult>, ApiError> {
    let invalid = || ApiError::Decode("invalid credential refresh response".into());
    if data.get("ok") != Some(&Value::Bool(true)) {
        return Err(invalid());
    }
    let results = data
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    results
        .iter()
        .map(|entry| {
            let id = opt_text(entry.get("id"));
            let success = entry.get("success").and_then(Value::as_bool);
            match (id, success) {
                (Some(id), Some(success)) => Ok(RefreshResult {
                    id,
                    success,
                    error: if success {
                        None
                    } else {
                        opt_text(entry.get("error"))
                    },
                }),
                _ => Err(ApiError::Decode("invalid credential refresh result".into())),
            }
        })
        .collect()
}

/// Refresh every credential; only whitelisted result fields are returned.
pub async fn refresh_all_credentials(client: &ApiClient) -> Result<Vec<RefreshResult>, ApiError> {
    let data = client
        .send_json(
            ApiRequest::post("/credentials/refresh")
                .json(&json!({ "all": true }))?
                .timeout(LONG_OPERATION_TIMEOUT_MS),
        )
        .await?;
    normalize_refresh_results(&data)
}

/// Download one credential file (`GET /credentials/download?name=`).
pub async fn download_credential(client: &ApiClient, name: &str) -> Result<String, ApiError> {
    Ok(client
        .send(ApiRequest::get("/credentials/download").query("name", name))
        .await?
        .body)
}

/// Live model ids registered for a credential (`GET /credentials/models?name=`).
pub async fn credential_models(client: &ApiClient, name: &str) -> Result<Vec<String>, ApiError> {
    let data = client
        .send_json(ApiRequest::get("/credentials/models").query("name", name))
        .await?;
    Ok(model_ids_from_payload(&data))
}

/// Built-in model ids for a channel (`GET /routing/model-definitions/{channel}`).
pub async fn channel_models(client: &ApiClient, channel: &str) -> Result<Vec<String>, ApiError> {
    let data = client
        .get_json(&format!(
            "/routing/model-definitions/{}",
            encode_segment(channel)
        ))
        .await?;
    Ok(model_ids_from_payload(&data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_table_matches_brands_and_invariants() {
        assert_eq!(PROVIDER_DESCRIPTORS.len(), PROVIDER_BRAND_ORDER.len());
        for brand in PROVIDER_BRAND_ORDER {
            let d = descriptor(brand);
            assert_eq!(d.id, brand);
            // A required base URL implies the field exists.
            assert!(!d.base_url_required || d.supports_base_url, "{brand:?}");
            assert!(d.supports_disabled && d.supports_priority && d.supports_prefix);
            // Credentials come from an API key or from api-key entries, never neither.
            assert!(d.supports_api_key ^ d.supports_api_key_entries, "{brand:?}");
            // Sponsors are fixed presets: no base URL, models, headers or test model.
            if brand.is_sponsor() {
                assert!(!d.supports_base_url && !d.supports_models && !d.supports_headers);
                assert!(!d.supports_test_model && brand.config_family().is_none());
            } else {
                assert_eq!(
                    ProviderBrand::from_family(brand.config_family().unwrap()),
                    Some(brand)
                );
            }
            // The serde id equals the TS id.
            assert_eq!(serde_json::to_value(brand).unwrap(), json!(brand.id()));
        }
        assert!(descriptor(B::Codex).supports_websockets && descriptor(B::Xai).supports_websockets);
        assert!(descriptor(B::Claude).supports_cloak);
        assert!(!descriptor(B::Vertex).supports_request_scoped_errors);
        assert_eq!(descriptor(B::OpenaiCompatibility).sheet_size, SheetSize::Lg);
        assert!(!descriptor(B::OpenaiCompatibility).supports_proxy_url);
        assert!(behavior_capabilities(B::Codex).alpha_search);
        assert!(!model_capabilities(B::Vertex).is_compat);
    }

    #[test]
    fn provider_groups_round_trip() {
        let raw = json!({"api-keys": {
            "claude": [{"name": "c", "base-url": "https://x", "priority": 2, "cloak": {"mode": "auto"},
                        "keys": [{"api-key": "sk-1", "weight": 2, "auth-index": "9", "note": "n"}],
                        "models": [{"name": "m", "alias": "a"}, "plain"],
                        "headers": {"X-A": "1"}, "excluded-models": ["*"]}],
            "openai-compatibility": [{"name": "o", "keys": []}, "junk"]
        }});
        let entries = providers_from_config(&raw);
        assert_eq!(entries.len(), 2);
        let c = &entries[0];
        assert_eq!(c.identity(), "claude:c");
        assert_eq!(c.keys[0].weight, Some(2));
        assert!(
            c.keys[0].extra.contains_key("note") && !c.keys[0].extra.contains_key("auth-index")
        );
        assert_eq!(c.models.len(), 2);
        assert!(c.extra.contains_key("cloak"));
        let back = provider_entry_to_value(c);
        assert_eq!(back["keys"][0]["api-key"], "sk-1");
        assert_eq!(back["cloak"]["mode"], "auto");
        assert_eq!(back["excluded-models"][0], "*");
        assert_eq!(normalize_provider_group("claude", 0, &back).unwrap(), *c);
        assert_eq!(
            next_group_name(&[json!({"name": "codex-1"})], "codex"),
            "codex-2"
        );
    }

    #[test]
    fn native_disable_uses_excluded_models_never_disabled_field() {
        // Native family: `*` in the group rule disables the inheriting keys.
        let raw = json!({"api-keys": {"codex": [
            {"name": "c", "excluded-models": ["gpt-x", "*"],
             "keys": [{"api-key": "a"}, {"api-key": "b"}]}
        ]}});
        let mut entry = providers_from_config(&raw).remove(0);
        assert!(entry.disabled);
        let same = provider_entry_to_value(&entry);
        assert!(same.get("disabled").is_none());
        assert_eq!(same["excluded-models"], json!(["gpt-x", "*"]));

        // Enabling strips `*` from the group and from keys that carry their own list.
        entry.disabled = false;
        entry.keys[1]
            .extra
            .insert("excluded-models".into(), json!(["*", "m"]));
        let enabled = provider_entry_to_value(&entry);
        assert!(enabled.get("disabled").is_none());
        assert_eq!(enabled["excluded-models"], json!(["gpt-x"]));
        assert_eq!(enabled["keys"][1]["excluded-models"], json!(["m"]));
        let back = normalize_provider_group("codex", 0, &enabled).unwrap();
        assert!(!back.disabled);

        // Disabling adds `*` to the group and to own key lists; no `disabled` field.
        let mut entry = back;
        entry.disabled = true;
        let disabled = provider_entry_to_value(&entry);
        assert!(disabled.get("disabled").is_none());
        assert_eq!(disabled["excluded-models"], json!(["gpt-x", "*"]));
        assert_eq!(disabled["keys"][1]["excluded-models"], json!(["m", "*"]));
        assert!(
            normalize_provider_group("codex", 0, &disabled)
                .unwrap()
                .disabled
        );

        // A key-level override that keeps one key on means the group is not disabled, and an
        // unrelated save leaves the per-key lists untouched.
        let partial = json!({"name": "p", "keys": [
            {"api-key": "a", "excluded-models": ["*"]}, {"api-key": "b"}
        ]});
        let entry = normalize_provider_group("gemini", 0, &partial).unwrap();
        assert!(!entry.disabled);
        let out = provider_entry_to_value(&entry);
        assert_eq!(out["keys"][0]["excluded-models"], json!(["*"]));
        assert!(out.get("excluded-models").is_none());

        // A stray `disabled` in a native document is never written back.
        let stray = json!({"name": "s", "disabled": true, "keys": [{"api-key": "a"}]});
        let entry = normalize_provider_group("claude", 0, &stray).unwrap();
        assert!(!entry.disabled);
        assert!(provider_entry_to_value(&entry).get("disabled").is_none());
    }

    #[test]
    fn openai_compat_keeps_disabled_field_and_keys_always_serialized() {
        let raw = json!({"name": "o", "disabled": true, "keys": []});
        let entry = normalize_provider_group("openai-compatibility", 0, &raw).unwrap();
        assert!(entry.disabled);
        let out = provider_entry_to_value(&entry);
        assert_eq!(out["disabled"], json!(true));
        assert_eq!(out["keys"], json!([]));

        // A native group with no keys still writes `keys: []` (expandV8Groups requires it).
        let native = ProviderEntry {
            family: "vertex".into(),
            name: "v".into(),
            ..Default::default()
        };
        let out = provider_entry_to_value(&native);
        assert_eq!(out["keys"], json!([]));
        assert!(out.get("disabled").is_none());
        let off = ProviderEntry {
            disabled: true,
            ..native
        };
        assert_eq!(
            provider_entry_to_value(&off)["excluded-models"],
            json!(["*"])
        );
    }

    #[test]
    fn refresh_results_require_ok_envelope() {
        let good = json!({"ok": true, "results": [
            {"id": "a", "success": true, "error": "ignored", "token": "secret"},
            {"id": "b", "success": false, "error": "expired"}
        ]});
        let results = normalize_refresh_results(&good).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].error, None);
        assert_eq!(results[1].error.as_deref(), Some("expired"));
        assert!(normalize_refresh_results(&json!({"results": []})).is_err());
        assert!(normalize_refresh_results(&json!({"ok": "true", "results": []})).is_err());
        assert!(normalize_refresh_results(&json!({"ok": false, "results": []})).is_err());
        assert!(normalize_refresh_results(&json!({"ok": true})).is_err());
        assert!(normalize_refresh_results(&json!({"ok": true, "results": [{"id": "a"}]})).is_err());
    }

    #[test]
    fn provider_test_targets_and_oauth_keys() {
        let mut req = ProviderTestRequest {
            family: "openai-compatibility".into(),
            base_url: "api.example.com/v1".into(),
            api_key: Some("k".into()),
            ..Default::default()
        };
        let (url, headers) = provider_test_target(&req);
        assert_eq!(url, "http://api.example.com/v1/models");
        assert_eq!(headers["Authorization"], "Bearer k");
        req.family = "claude".into();
        req.base_url = String::new();
        let (url, headers) = provider_test_target(&req);
        assert_eq!(url, "https://api.anthropic.com/v1/models");
        assert_eq!(headers["x-api-key"], "k");
        req.family = "gemini".into();
        assert_eq!(
            provider_test_target(&req).0,
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        req.family = "codex".into();
        req.api_key = None;
        req.auth_index = Some("3".into());
        req.base_url = "https://h".into();
        assert_eq!(
            provider_test_target(&req).1["Authorization"],
            "Bearer $TOKEN$"
        );

        assert_eq!(
            model_ids_from_payload(&json!({"data": [{"id": "a"}, {"id": "A"}, {"id": "b"}]})),
            vec!["a", "b"]
        );
        assert_eq!(
            model_ids_from_payload(&json!({"models": [{"name": "models/g1"}]})),
            vec!["g1"]
        );
        assert_eq!(oauth_provider_path_key(" Anthropic ").unwrap(), "claude");
        assert_eq!(oauth_provider_path_key("muse").unwrap(), "meta");
        assert!(oauth_provider_path_key("../x").is_err());
    }

    #[test]
    fn batch_and_api_call_normalization() {
        let requested = vec!["a.json".to_string()];
        let ok = normalize_batch(&json!({"status": "ok"}), "uploaded", &requested);
        assert_eq!((ok.count, ok.files.clone()), (1, requested.clone()));
        let partial = normalize_batch(
            &json!({"failed": [{"name": "a.json", "message": "bad"}]}),
            "uploaded",
            &requested,
        );
        assert_eq!(partial.status, "partial");
        assert_eq!(partial.count, 0);
        assert_eq!(partial.failed[0].error, "bad");
        let call = normalize_api_call(
            &json!({"status_code": 200, "header": {"A": ["1"]}, "body": "{\"data\":[]}"}),
        );
        assert_eq!(call.status_code, 200);
        assert_eq!(call.body, Some(json!({"data": []})));
        let multipart = RequestBody::multipart_files("file", &[("a\".json".into(), "{}".into())]);
        assert!(
            multipart
                .content_type
                .starts_with("multipart/form-data; boundary=")
        );
        assert!(multipart.content.contains("filename=\"a_.json\""));
    }
}
