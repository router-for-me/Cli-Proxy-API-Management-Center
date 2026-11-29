//! Plugins (`services/api/plugins.ts`). Every call is gated on the backend advertising plugin
//! support (`X-CPA-Support-Plugin`); plugin menus keep their backend-declared paths.

use serde_json::{Map, Value, json};

use super::http::{ApiClient, ApiError, ApiRequest, Target, encode_segment};
use super::json::{string_list, text};
use super::types::{
    PluginConfigField, PluginEntry, PluginInstallResult, PluginList, PluginMenu, PluginStore,
    PluginStoreEntry,
};

/// Plugin routes exist only when the backend said so. An unknown state (no response yet) is
/// treated as unsupported, as the React router does.
pub fn ensure_plugin_support(client: &ApiClient) -> Result<(), ApiError> {
    if client.supports_plugins() {
        Ok(())
    } else {
        Err(ApiError::PluginsUnsupported)
    }
}

fn plugin_path(id: &str, suffix: &str) -> String {
    format!("/plugins/{}{suffix}", encode_segment(id))
}

fn plugin_config_path(id: &str, suffix: &str) -> String {
    format!("/config/plugins/configs/{}{suffix}", encode_segment(id))
}

/// Backend entry text is escaped with Go's `html.EscapeString`; undo exactly that, once.
pub fn decode_entry_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let mapped = [
            ("&amp;", '&'),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&#34;", '"'),
            ("&#39;", '\''),
        ]
        .into_iter()
        .find(|(entity, _)| tail.starts_with(entity));
        match mapped {
            Some((entity, ch)) => {
                out.push(ch);
                rest = &tail[entity.len()..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn as_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(other) => other.to_string(),
    }
}

fn is_true(value: Option<&Value>) -> bool {
    value == Some(&Value::Bool(true))
}

fn oauth_key(value: &str) -> Option<String> {
    let mut key = value.trim().to_ascii_lowercase();
    if key == "muse" {
        key = "meta".into();
    }
    (!key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
    .then_some(key)
}

fn normalize_config_fields(value: Option<&Value>) -> Vec<PluginConfigField> {
    value
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .filter_map(|f| {
                    let r = f.as_object()?;
                    let name = as_string(r.get("name"));
                    (!name.is_empty()).then(|| PluginConfigField {
                        name,
                        field_type: Some(as_string(r.get("type")))
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| "string".into()),
                        enum_values: string_list(r.get("enum_values")),
                        description: as_string(r.get("description")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_menus(value: Option<&Value>) -> Vec<PluginMenu> {
    value
        .and_then(Value::as_array)
        .map(|menus| {
            menus
                .iter()
                .filter_map(|m| {
                    let r = m.as_object()?;
                    let path = as_string(r.get("path"));
                    let menu = as_string(r.get("menu"));
                    (!path.is_empty() || !menu.is_empty()).then(|| PluginMenu {
                        path,
                        menu,
                        description: as_string(r.get("description")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn normalize_plugin_entry(value: &Value) -> Option<PluginEntry> {
    let r = value.as_object()?;
    let id = as_string(r.get("id"));
    if id.is_empty() {
        return None;
    }
    let metadata = r.get("metadata").and_then(Value::as_object);
    let meta = |k: &str| as_string(metadata.and_then(|m| m.get(k)));
    let mut oauth_providers: Vec<String> = Vec::new();
    for item in r
        .get("oauth_providers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(k) = item.as_str().and_then(oauth_key)
            && !oauth_providers.contains(&k)
        {
            oauth_providers.push(k);
        }
    }
    if oauth_providers.is_empty() {
        // Older backends only send the singular field.
        if let Some(k) = r
            .get("oauth_provider")
            .and_then(Value::as_str)
            .and_then(oauth_key)
        {
            oauth_providers.push(k);
        }
    }
    let config_fields = {
        let own = normalize_config_fields(r.get("config_fields"));
        if own.is_empty() {
            normalize_config_fields(metadata.and_then(|m| m.get("config_fields")))
        } else {
            own
        }
    };
    let logo = Some(as_string(r.get("logo")))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| meta("logo"));
    let quota_provider = as_string(r.get("quota_provider")).to_ascii_lowercase();
    Some(PluginEntry {
        id,
        path: as_string(r.get("path")),
        name: decode_entry_text(&meta("name")),
        version: meta("version"),
        author: decode_entry_text(&meta("author")),
        configured: is_true(r.get("configured")),
        registered: is_true(r.get("registered")),
        enabled: r.get("enabled") != Some(&Value::Bool(false)),
        effective_enabled: is_true(r.get("effective_enabled")),
        supports_oauth: is_true(r.get("supports_oauth")),
        oauth_providers,
        supports_quota: is_true(r.get("supports_quota")),
        quota_provider: (!quota_provider.is_empty()).then_some(quota_provider),
        logo,
        config_fields,
        menus: normalize_menus(r.get("menus")),
    })
}

pub fn normalize_plugin_list(value: &Value) -> PluginList {
    PluginList {
        plugins_enabled: is_true(value.get("plugins_enabled")),
        plugins_dir: Some(as_string(value.get("plugins_dir")))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "plugins".into()),
        plugins: value
            .get("plugins")
            .and_then(Value::as_array)
            .map(|p| p.iter().filter_map(normalize_plugin_entry).collect())
            .unwrap_or_default(),
    }
}

fn normalize_store_entry(value: &Value) -> Option<PluginStoreEntry> {
    let r = value.as_object()?;
    let id = as_string(r.get("id"));
    if id.is_empty() {
        return None;
    }
    let source_id = as_string(r.get("source_id"));
    let store_id = Some(as_string(r.get("store_id")))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if source_id.is_empty() {
                id.clone()
            } else {
                format!("{source_id}/{id}")
            }
        });
    Some(PluginStoreEntry {
        store_id,
        source_name: as_string(r.get("source_name")),
        name: decode_entry_text(&as_string(r.get("name"))),
        description: decode_entry_text(&as_string(r.get("description"))),
        author: decode_entry_text(&as_string(r.get("author"))),
        version: as_string(r.get("version")),
        install_type: as_string(r.get("install_type")),
        installed: is_true(r.get("installed")),
        installed_version: as_string(r.get("installed_version")),
        enabled: is_true(r.get("enabled")),
        update_available: is_true(r.get("update_available")),
        tags: string_list(r.get("tags")),
        source_id,
        id,
    })
}

pub fn normalize_plugin_store(value: &Value) -> PluginStore {
    PluginStore {
        plugins_enabled: is_true(value.get("plugins_enabled")),
        plugins_dir: Some(as_string(value.get("plugins_dir")))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "plugins".into()),
        source_errors: value
            .get("source_errors")
            .and_then(Value::as_array)
            .map(|errors| {
                errors
                    .iter()
                    .filter_map(|e| {
                        let message = as_string(e.get("message").or_else(|| e.get("error")));
                        let source = as_string(e.get("source_name").or_else(|| e.get("source_id")));
                        match (source.is_empty(), message.is_empty()) {
                            (_, true) => None,
                            (true, false) => Some(message),
                            (false, false) => Some(format!("{source}: {message}")),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default(),
        plugins: value
            .get("plugins")
            .and_then(Value::as_array)
            .map(|p| p.iter().filter_map(normalize_store_entry).collect())
            .unwrap_or_default(),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Requests                                                                                     */
/* ------------------------------------------------------------------------------------------ */

pub async fn list_plugins(client: &ApiClient) -> Result<PluginList, ApiError> {
    ensure_plugin_support(client)?;
    Ok(normalize_plugin_list(&client.get_json("/plugins").await?))
}

/// Enable/disable through the v8 config tree.
pub async fn set_plugin_enabled(
    client: &ApiClient,
    id: &str,
    enabled: bool,
) -> Result<(), ApiError> {
    ensure_plugin_support(client)?;
    client
        .put_json(&plugin_config_path(id, "/enabled"), &json!(enabled))
        .await
        .map(|_| ())
}

pub async fn delete_plugin(client: &ApiClient, id: &str) -> Result<Value, ApiError> {
    ensure_plugin_support(client)?;
    client.delete(&plugin_path(id, "")).await
}

/// The plugin instance config; an absent one is `{}`.
pub async fn get_plugin_config(
    client: &ApiClient,
    id: &str,
) -> Result<Map<String, Value>, ApiError> {
    ensure_plugin_support(client)?;
    let value =
        super::config::get_config_value(client, &plugin_config_path(id, ""), json!({})).await?;
    Ok(value.as_object().cloned().unwrap_or_default())
}

/// Merge touched fields into the latest object (`null` removes a field) and replace only this
/// plugin's config, never the whole tree.
pub async fn patch_plugin_config(
    client: &ApiClient,
    id: &str,
    changes: &Map<String, Value>,
) -> Result<(), ApiError> {
    let guard = client.guard();
    let mut next = get_plugin_config(client, id).await?;
    guard.check()?;
    for (key, value) in changes {
        if value.is_null() {
            next.remove(key);
        } else {
            next.insert(key.clone(), value.clone());
        }
    }
    client
        .put_json(&plugin_config_path(id, ""), &Value::Object(next))
        .await
        .map(|_| ())
}

pub async fn list_plugin_store(client: &ApiClient) -> Result<PluginStore, ApiError> {
    ensure_plugin_support(client)?;
    Ok(normalize_plugin_store(
        &client.get_json("/plugins/store").await?,
    ))
}

pub async fn install_plugin(
    client: &ApiClient,
    id: &str,
    source_id: Option<&str>,
    version: Option<&str>,
) -> Result<PluginInstallResult, ApiError> {
    ensure_plugin_support(client)?;
    let source_id = source_id.map(str::trim).filter(|s| !s.is_empty());
    let version = version.map(str::trim).filter(|s| !s.is_empty());
    let mut request = ApiRequest::post(&format!("/plugins/store/{}/install", encode_segment(id)))
        .query_opt("source", source_id)
        .query_opt("version", version);
    if let Some(v) = version {
        request = request.json(&json!({ "version": v }))?;
    }
    let data = client.send_json(request).await?;
    Ok(PluginInstallResult {
        status: text(data.get("status")),
        id: text(data.get("id")),
        version: text(data.get("version")),
        source_id: text(data.get("source_id")),
        plugins_enabled: is_true(data.get("plugins_enabled")),
        restart_required: is_true(data.get("restart_required")),
    })
}

/// URL for a plugin menu/resource, using the backend-declared path unchanged: absolute URLs
/// stay absolute, and server paths resolve from the root (not `/v8/management`).
pub fn plugin_resource_target(declared_path: &str) -> Target {
    let p = declared_path.trim();
    let lower = p.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Target::Absolute(p.to_string())
    } else {
        Target::Root(p.to_string())
    }
}

pub fn plugin_resource_url(client: &ApiClient, declared_path: &str) -> String {
    client.url_for(&plugin_resource_target(declared_path))
}

/// The request for a plugin resource. It never carries the management key: the declared path
/// may point at another origin, and plugin resources are not management endpoints.
pub fn plugin_resource_request(declared_path: &str) -> ApiRequest {
    ApiRequest::new(
        super::http::Method::Get,
        plugin_resource_target(declared_path),
    )
    .without_management_auth()
}

/// Fetch a plugin resource (custom HTTP extension) at its declared path.
pub async fn fetch_plugin_resource(
    client: &ApiClient,
    declared_path: &str,
) -> Result<String, ApiError> {
    ensure_plugin_support(client)?;
    Ok(client
        .send(plugin_resource_request(declared_path))
        .await?
        .body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_plugins_and_store() {
        let list = normalize_plugin_list(&json!({
            "plugins_enabled": true,
            "plugins": [
                {"id": "q", "enabled": null, "supports_quota": true, "quota_provider": "Kimi",
                 "oauth_provider": "Muse", "metadata": {"name": "Q &amp;lt; R", "logo": "l.png",
                 "config_fields": [{"name": "token", "enum_values": ["a"]}]},
                 "menus": [{"path": "/plugins/q/ui", "menu": "Q"}, {}]},
                {"id": ""}
            ]
        }));
        assert!(list.plugins_enabled);
        assert_eq!(list.plugins_dir, "plugins");
        let p = &list.plugins[0];
        assert!(p.enabled, "only an explicit false disables");
        assert_eq!(p.name, "Q &lt; R", "decoded exactly once");
        assert_eq!(p.oauth_providers, vec!["meta"]);
        assert_eq!(p.quota_provider.as_deref(), Some("kimi"));
        assert_eq!(p.logo, "l.png");
        assert_eq!(p.config_fields[0].field_type, "string");
        assert_eq!(p.menus.len(), 1);

        let store = normalize_plugin_store(&json!({"plugins": [{"id": "x", "source_id": "s"}],
            "source_errors": [{"source_name": "s", "message": "down"}]}));
        assert_eq!(store.plugins[0].store_id, "s/x");
        assert_eq!(store.source_errors, vec!["s: down"]);
    }

    #[test]
    fn plugin_calls_are_gated_and_paths_preserved() {
        let client = ApiClient::new("h:1", "k");
        let err = crate::api::block_on(list_plugins(&client)).unwrap_err();
        assert_eq!(err, ApiError::PluginsUnsupported);
        assert_eq!(
            plugin_resource_url(&client, "/plugins/q/ui"),
            "http://h:1/plugins/q/ui"
        );
        assert_eq!(
            plugin_resource_url(&client, "https://cdn.example/x"),
            "https://cdn.example/x"
        );
        assert_eq!(
            plugin_config_path("a/b", "/enabled"),
            "/config/plugins/configs/a%2Fb/enabled"
        );
    }

    #[test]
    fn plugin_resource_requests_never_carry_the_management_key() {
        for path in [
            "https://cdn.example/x",
            "/plugins/q/ui",
            "//evil.example/steal",
        ] {
            let request = plugin_resource_request(path);
            assert!(!request.management_auth, "{path}");
            assert!(!request.is_management(), "{path}");
            assert!(request.headers.is_empty(), "{path}");
        }
        assert_eq!(
            plugin_resource_url(&ApiClient::new("h:1", "k"), "//evil.example/steal"),
            "http://h:1/evil.example/steal"
        );
    }
}
