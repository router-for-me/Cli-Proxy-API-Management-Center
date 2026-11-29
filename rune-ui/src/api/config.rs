//! v8 configuration: full-document fetch with a TTL cache, YAML/JSON reads and writes, path
//! values, proxy client API keys, the public `/v1/models` list, catalog refresh and the
//! latest-version check.

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use super::http::{ApiClient, ApiError, ApiRequest, Method, RequestBody, Target, now_ms};
use super::json::{opt_text, string_list};
use super::types::{ConfigDocument, LatestVersionInfo, ModelEntry};

/// Full-config cache lifetime (`useConfigStore`).
pub const CONFIG_CACHE_TTL_MS: i64 = 30_000;
pub const API_KEYS_PATH: &str = "/config/access/api-keys";

/* ------------------------------------------------------------------------------------------ */
/* Full document                                                                                */
/* ------------------------------------------------------------------------------------------ */

/// `GET /config` with its ETag.
pub async fn get_config(client: &ApiClient) -> Result<ConfigDocument, ApiError> {
    let response = client.send(ApiRequest::get("/config")).await?;
    Ok(ConfigDocument {
        value: response.json_value()?,
        etag: response.header("etag").map(str::to_string),
    })
}

fn with_if_match(request: ApiRequest, etag: Option<&str>) -> ApiRequest {
    match etag.filter(|e| !e.is_empty()) {
        Some(e) => request.header("If-Match", e),
        None => request,
    }
}

fn map_precondition(error: ApiError) -> ApiError {
    if error.status() == Some(412) {
        ApiError::Conflict(
            "The configuration was saved by someone else; reload and try again.".into(),
        )
    } else {
        error
    }
}

/// `PATCH /config`: the v8 PATCH merges objects recursively and replaces lists whole. With an
/// ETag the write fails with [`ApiError::Conflict`] when another writer saved first.
pub async fn patch_config(
    client: &ApiClient,
    patch: &Value,
    if_match: Option<&str>,
) -> Result<(), ApiError> {
    let request = with_if_match(ApiRequest::patch("/config").json(patch)?, if_match);
    client
        .send(request)
        .await
        .map(|_| ())
        .map_err(map_precondition)
}

/// `PUT /config`: replace the whole document.
pub async fn put_config(
    client: &ApiClient,
    document: &Value,
    if_match: Option<&str>,
) -> Result<(), ApiError> {
    let request = with_if_match(ApiRequest::put("/config").json(document)?, if_match);
    client
        .send(request)
        .await
        .map(|_| ())
        .map_err(map_precondition)
}

/// `GET /config.yaml` as text (comments preserved).
pub async fn get_config_yaml(client: &ApiClient) -> Result<(String, Option<String>), ApiError> {
    let response = client
        .send(
            ApiRequest::get("/config.yaml")
                .header("Accept", "application/yaml, text/yaml, text/plain"),
        )
        .await?;
    let etag = response.header("etag").map(str::to_string);
    Ok((response.body, etag))
}

/// `PUT /config.yaml`. The YAML is validated locally first.
pub async fn put_config_yaml(
    client: &ApiClient,
    yaml: &str,
    if_match: Option<&str>,
) -> Result<(), ApiError> {
    yaml_to_json(yaml)?;
    let request = ApiRequest::put("/config.yaml")
        .header("Accept", "application/json, text/plain, */*")
        .body(RequestBody::text("application/yaml", yaml));
    client
        .send(with_if_match(request, if_match))
        .await
        .map(|_| ())
        .map_err(map_precondition)
}

/// Parse YAML into JSON (for previews and imports).
pub fn yaml_to_json(yaml: &str) -> Result<Value, ApiError> {
    let parsed: serde_yaml::Value = serde_yaml::from_str(yaml)
        .map_err(|e| ApiError::InvalidInput(format!("invalid YAML: {e}")))?;
    serde_json::to_value(parsed)
        .map_err(|e| ApiError::InvalidInput(format!("unsupported YAML: {e}")))
}

pub fn json_to_yaml(value: &Value) -> Result<String, ApiError> {
    serde_yaml::to_string(value).map_err(|e| ApiError::InvalidInput(e.to_string()))
}

/// Local preview of a v8 `PATCH /config`: objects merge recursively, every other value
/// (lists, scalars, `null`) replaces the target.
pub fn apply_v8_patch(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(t), Value::Object(p)) => {
            for (key, value) in p {
                match t.get_mut(key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        apply_v8_patch(existing, value)
                    }
                    _ => {
                        t.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (target, patch) => *target = patch.clone(),
    }
}

/// Minimal patch turning `from` into `to` under v8 semantics (objects recurse, others replace;
/// removed keys become `null`). `None` when equal.
pub fn diff_to_v8_patch(from: &Value, to: &Value) -> Option<Value> {
    match (from, to) {
        (Value::Object(f), Value::Object(t)) => {
            let mut patch = Map::new();
            for (key, value) in t {
                match f.get(key) {
                    Some(old) => {
                        if let Some(p) = diff_to_v8_patch(old, value) {
                            patch.insert(key.clone(), p);
                        }
                    }
                    None => {
                        patch.insert(key.clone(), value.clone());
                    }
                }
            }
            for key in f.keys().filter(|k| !t.contains_key(*k)) {
                patch.insert(key.clone(), Value::Null);
            }
            (!patch.is_empty()).then_some(Value::Object(patch))
        }
        _ => (from != to).then(|| to.clone()),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* TTL cache                                                                                    */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Default)]
struct CacheState {
    document: Option<ConfigDocument>,
    fetched_at_ms: i64,
    revision: u64,
}

/// Shared full-config cache keyed by connection revision. Clones share the cache.
///
/// Requests are not deduplicated across concurrent callers (there is no shared future in this
/// dependency set); views should route config reads through one owner.
#[derive(Debug, Clone)]
pub struct ConfigCache {
    state: Arc<Mutex<CacheState>>,
    ttl_ms: i64,
}

impl Default for ConfigCache {
    fn default() -> Self {
        Self::new(CONFIG_CACHE_TTL_MS)
    }
}

impl ConfigCache {
    pub fn new(ttl_ms: i64) -> Self {
        Self {
            state: Arc::default(),
            ttl_ms,
        }
    }

    /// The cached document when it belongs to the client's connection and is fresh at `now`.
    pub fn peek_at(&self, client: &ApiClient, now: i64) -> Option<ConfigDocument> {
        let state = self.state.lock().ok()?;
        let fresh = now - state.fetched_at_ms < self.ttl_ms;
        (state.revision == client.connection_revision() && fresh)
            .then(|| state.document.clone())
            .flatten()
    }

    pub fn peek(&self, client: &ApiClient) -> Option<ConfigDocument> {
        self.peek_at(client, now_ms())
    }

    /// Store a document read or written by `client` (ignored when the client is stale).
    pub fn store_at(&self, client: &ApiClient, document: ConfigDocument, now: i64) {
        if !client.is_current() {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            state.document = Some(document);
            state.fetched_at_ms = now;
            state.revision = client.connection_revision();
        }
    }

    pub fn invalidate(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = CacheState::default();
        }
    }

    /// `fetchConfig(forceRefresh)`.
    pub async fn fetch(
        &self,
        client: &ApiClient,
        force_refresh: bool,
    ) -> Result<ConfigDocument, ApiError> {
        if !force_refresh && let Some(doc) = self.peek(client) {
            return Ok(doc);
        }
        let document = get_config(client).await?;
        self.store_at(client, document.clone(), now_ms());
        Ok(document)
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Path values                                                                                  */
/* ------------------------------------------------------------------------------------------ */

fn config_path(path: &str) -> String {
    let trimmed = path.trim().trim_start_matches('/');
    let trimmed = trimmed.strip_prefix("config/").unwrap_or(trimmed);
    format!("/config/{trimmed}")
}

/// `GET /config/<path>`; only an absent persisted field (404 `not_found`) yields `default`.
pub async fn get_config_value(
    client: &ApiClient,
    path: &str,
    default: Value,
) -> Result<Value, ApiError> {
    match client.get_json(&config_path(path)).await {
        Ok(v) => Ok(v),
        Err(e) if e.is_missing_config_value() => Ok(default),
        Err(e) => Err(e),
    }
}

pub async fn put_config_value(
    client: &ApiClient,
    path: &str,
    value: &Value,
) -> Result<(), ApiError> {
    client.put_json(&config_path(path), value).await.map(|_| ())
}

pub async fn delete_config_value(client: &ApiClient, path: &str) -> Result<(), ApiError> {
    client.delete(&config_path(path)).await.map(|_| ())
}

/// Request-log toggle.
pub async fn set_request_log(client: &ApiClient, enabled: bool) -> Result<(), ApiError> {
    put_config_value(client, "observability/logs/request-log", &json!(enabled)).await
}

/* ------------------------------------------------------------------------------------------ */
/* Proxy client API keys                                                                        */
/* ------------------------------------------------------------------------------------------ */

pub async fn list_api_keys(client: &ApiClient) -> Result<Vec<String>, ApiError> {
    let value = get_config_value(client, API_KEYS_PATH, json!([])).await?;
    Ok(value
        .as_array()
        .map(|keys| {
            keys.iter()
                .map(|k| match k {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect()
        })
        .unwrap_or_default())
}

pub async fn replace_api_keys(client: &ApiClient, keys: &[String]) -> Result<(), ApiError> {
    client.put_json(API_KEYS_PATH, &keys).await.map(|_| ())
}

async fn edit_api_keys(
    client: &ApiClient,
    edit: impl FnOnce(&mut Vec<String>) -> Result<(), ApiError>,
) -> Result<(), ApiError> {
    let guard = client.guard();
    let mut keys = list_api_keys(client).await?;
    guard.check()?;
    edit(&mut keys)?;
    replace_api_keys(client, &keys).await
}

fn check_index(keys: &[String], index: usize) -> Result<(), ApiError> {
    if index < keys.len() {
        Ok(())
    } else {
        Err(ApiError::InvalidInput("API key index out of range".into()))
    }
}

pub async fn add_api_key(client: &ApiClient, key: &str) -> Result<(), ApiError> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err(ApiError::InvalidInput("API key is empty".into()));
    }
    edit_api_keys(client, |keys| {
        keys.push(key);
        Ok(())
    })
    .await
}

pub async fn update_api_key(client: &ApiClient, index: usize, value: &str) -> Result<(), ApiError> {
    let value = value.to_string();
    edit_api_keys(client, |keys| {
        check_index(keys, index)?;
        keys[index] = value;
        Ok(())
    })
    .await
}

pub async fn delete_api_key(client: &ApiClient, index: usize) -> Result<(), ApiError> {
    edit_api_keys(client, |keys| {
        check_index(keys, index)?;
        keys.remove(index);
        Ok(())
    })
    .await
}

/* ------------------------------------------------------------------------------------------ */
/* Models and version                                                                           */
/* ------------------------------------------------------------------------------------------ */

/// Normalize a model list payload (`data[]`, `models[]` or a bare list), deduplicated.
pub fn normalize_model_list(payload: &Value) -> Vec<ModelEntry> {
    let list = payload
        .get("data")
        .or_else(|| payload.get("models"))
        .unwrap_or(payload);
    let mut out: Vec<ModelEntry> = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        let entry = match item {
            Value::String(s) => ModelEntry {
                id: s.trim().into(),
                ..Default::default()
            },
            Value::Object(r) => ModelEntry {
                id: opt_text(r.get("id"))
                    .or_else(|| opt_text(r.get("name")))
                    .unwrap_or_default(),
                owned_by: opt_text(r.get("owned_by")),
                display_name: opt_text(r.get("display_name"))
                    .or_else(|| opt_text(r.get("displayName"))),
            },
            _ => continue,
        };
        if !entry.id.is_empty() && !out.iter().any(|m| m.id.eq_ignore_ascii_case(&entry.id)) {
            out.push(entry);
        }
    }
    out
}

/// The public model list at the server root (`/v1/models`), authenticated with a proxy client
/// API key, never the management key.
pub async fn fetch_public_models(
    client: &ApiClient,
    api_key: Option<&str>,
) -> Result<Vec<ModelEntry>, ApiError> {
    let mut request =
        ApiRequest::new(Method::Get, Target::Root("/v1/models".into())).without_management_auth();
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    Ok(normalize_model_list(&client.send_json(request).await?))
}

/// Refresh the global model catalogs (not credentials). Returns changed providers.
pub async fn refresh_catalog(client: &ApiClient) -> Result<Vec<String>, ApiError> {
    let data = client.post_empty("/models/refresh").await?;
    Ok(string_list(data.get("changed_providers")))
}

/// `GET /server/latest-version`.
pub async fn check_latest_version(client: &ApiClient) -> Result<LatestVersionInfo, ApiError> {
    Ok(normalize_latest_version(
        &client.get_json("/server/latest-version").await?,
    ))
}

pub fn normalize_latest_version(data: &Value) -> LatestVersionInfo {
    let pick = |keys: &[&str]| keys.iter().find_map(|k| opt_text(data.get(*k)));
    LatestVersionInfo {
        latest_version: pick(&["latest-version", "latest_version", "latest"]),
        current_version: pick(&["current-version", "current_version", "current"]),
        update_available: ["update-available", "update_available", "has_update"]
            .iter()
            .find_map(|k| data.get(*k).and_then(Value::as_bool)),
        release_url: pick(&["release-url", "release_url", "url", "html_url"]),
        raw: data.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v8_patch_merges_objects_and_replaces_lists() {
        let mut doc = json!({"routing": {"strategy": "round-robin", "retry": {"request-retry": 1}},
                             "api-keys": {"codex": [1, 2]}, "debug": true});
        let patch = json!({"routing": {"retry": {"max-retry-credentials": 2}}, "api-keys": {"codex": [3]},
                           "debug": null});
        apply_v8_patch(&mut doc, &patch);
        assert_eq!(doc["routing"]["strategy"], "round-robin");
        assert_eq!(
            doc["routing"]["retry"],
            json!({"request-retry": 1, "max-retry-credentials": 2})
        );
        assert_eq!(doc["api-keys"]["codex"], json!([3]));
        assert_eq!(doc["debug"], Value::Null);

        let from = json!({"a": {"b": 1, "c": 2}, "d": [1]});
        let to = json!({"a": {"b": 1, "c": 3}, "d": [1], "e": "x"});
        assert_eq!(
            diff_to_v8_patch(&from, &to),
            Some(json!({"a": {"c": 3}, "e": "x"}))
        );
        assert_eq!(diff_to_v8_patch(&from, &from), None);
    }

    #[test]
    fn yaml_round_trip_and_paths() {
        let value = yaml_to_json("routing:\n  strategy: fill-first\napi-keys: {}\n").unwrap();
        assert_eq!(value["routing"]["strategy"], "fill-first");
        assert!(yaml_to_json("a: [").is_err());
        assert!(json_to_yaml(&value).unwrap().contains("fill-first"));
        assert_eq!(config_path("access/api-keys"), "/config/access/api-keys");
        assert_eq!(config_path(API_KEYS_PATH), "/config/access/api-keys");
    }

    #[test]
    fn cache_respects_ttl_and_connection() {
        let mut client = ApiClient::new("h:1", "k");
        let cache = ConfigCache::new(1_000);
        cache.store_at(&client, ConfigDocument::new(json!({"x": 1})), 10_000);
        assert!(cache.peek_at(&client, 10_500).is_some());
        assert!(cache.peek_at(&client, 11_000).is_none(), "expired");
        client.set_config("h:2", "k", None);
        assert!(cache.peek_at(&client, 10_500).is_none(), "other connection");
        cache.invalidate();
        assert!(cache.peek_at(&client, 0).is_none());
    }

    #[test]
    fn model_lists_and_version() {
        let models = normalize_model_list(
            &json!({"data": [{"id": "a", "owned_by": "o"}, {"id": "A"}, "b", 3]}),
        );
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(models[0].owned_by.as_deref(), Some("o"));
        let v = normalize_latest_version(&json!({"latest-version": "v8.2.0"}));
        assert_eq!(v.latest_version.as_deref(), Some("v8.2.0"));
    }
}
