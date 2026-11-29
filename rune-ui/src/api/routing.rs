//! Routing board (`services/api/routing.ts`).
//!
//! Normalizes the stored v8 configuration and the credential list into routing members and
//! writes a plan back. There is no backend transaction across credentials and configuration:
//! credentials are written one by one first (each can be retried on its own), then every
//! config-side change goes out as a single `PATCH /config` built against a fresh document.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::http::{ApiClient, ApiError, ConnectionGuard};
use super::json::{integer, path, string_list, text};
use super::types::{
    AuthFileItem, RoutingApplyResult, RoutingBoard, RoutingFailure, RoutingMember,
    RoutingMemberKind, RoutingMemberLocation, RoutingModelSource, RoutingPlan, RoutingSettings,
    RoutingStrategy, RoutingWeightSlot,
};

/// v8 `api-keys.<family>` lists whose keys schedule one by one.
pub const ROUTING_KEY_FAMILIES: [&str; 7] = [
    "gemini",
    "interactions",
    "codex",
    "meta",
    "xai",
    "claude",
    "vertex",
];
pub const ROUTING_COMPAT_FAMILY: &str = "openai-compatibility";
/// CPA disables a config API key by excluding every model.
pub const DISABLE_ALL_MODELS_RULE: &str = "*";
pub const CONFLICT_MESSAGE: &str =
    "The configuration changed since the board was loaded; refresh and try again.";

/// Built-in model channel CPA registers for a config API key without its own model list.
pub fn key_family_channel(family: &str) -> &str {
    match family {
        "interactions" => "gemini-interactions",
        other => other,
    }
}

fn conflict() -> ApiError {
    ApiError::Conflict(CONFLICT_MESSAGE.into())
}

/* ------------------------------------------------------------------------------------------ */
/* Reading                                                                                      */
/* ------------------------------------------------------------------------------------------ */

/// `maskApiKey` in `utils/format.ts`.
pub fn mask_api_key(key: &str) -> String {
    let trimmed: Vec<char> = key.trim().chars().collect();
    if trimmed.is_empty() {
        return String::new();
    }
    let visible = if trimmed.len() < 4 { 1 } else { 2 };
    let start: String = trimmed[..visible.min(trimmed.len())].iter().collect();
    let end: String = trimmed[trimmed.len().saturating_sub(visible)..]
        .iter()
        .collect();
    let masked = "*".repeat((10usize.saturating_sub(visible * 2)).max(1));
    format!("{start}{masked}{end}")
}

pub fn normalize_routing_strategy(value: Option<&Value>) -> RoutingStrategy {
    let t = text(value).to_ascii_lowercase().replace([' ', '_'], "-");
    match t.as_str() {
        "weighted-round-robin" | "weightedroundrobin" | "wrr" => {
            RoutingStrategy::WeightedRoundRobin
        }
        "fill-first" | "fillfirst" | "ff" => RoutingStrategy::FillFirst,
        // CPA runs an unrecognised strategy as round-robin.
        _ => RoutingStrategy::RoundRobin,
    }
}

pub fn read_routing_settings(raw: &Value) -> RoutingSettings {
    RoutingSettings {
        strategy: normalize_routing_strategy(path(raw, &["routing", "strategy"])),
        session_affinity: path(raw, &["routing", "session-affinity"]) == Some(&Value::Bool(true)),
        request_retry: integer(path(raw, &["routing", "retry", "request-retry"]))
            .unwrap_or(0)
            .max(0),
        max_retry_credentials: integer(path(raw, &["routing", "retry", "max-retry-credentials"]))
            .unwrap_or(0)
            .max(0),
    }
}

fn read_groups<'a>(raw: &'a Value, family: &str) -> &'a [Value] {
    path(raw, &["api-keys", family])
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Configured models are callable by alias, else name; deduped case-insensitively.
fn read_model_ids(value: Option<&Value>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut ids = Vec::new();
    for entry in value.and_then(Value::as_array).into_iter().flatten() {
        let Some(r) = entry.as_object() else { continue };
        let alias = text(r.get("alias"));
        let id = if alias.is_empty() {
            text(r.get("name"))
        } else {
            alias
        };
        if !id.is_empty() && seen.insert(id.to_lowercase()) {
            ids.push(id);
        }
    }
    ids
}

fn read_host(value: Option<&Value>) -> String {
    let t = text(value);
    let without_scheme = t.split_once("://").map(|(_, rest)| rest).unwrap_or(&t);
    let host = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    if host.is_empty() { t } else { host.to_string() }
}

fn key_members(raw: &Value, family: &str) -> Vec<RoutingMember> {
    let mut members = Vec::new();
    for (group_index, group) in read_groups(raw, family).iter().enumerate() {
        let Some(g) = group.as_object() else { continue };
        let Some(keys) = g.get("keys").and_then(Value::as_array) else {
            continue;
        };
        for (key_index, key) in keys.iter().enumerate() {
            let Some(k) = key.as_object() else { continue };
            // Group fields are shared; a non-null key field overrides them.
            let mut effective = g.clone();
            for (field, value) in k {
                if !value.is_null() {
                    effective.insert(field.clone(), value.clone());
                }
            }
            let api_key = text(k.get("api-key"));
            let excluded = string_list(effective.get("excluded-models"));
            let models = read_model_ids(effective.get("models"));
            let group_name = text(g.get("name"));
            let host = read_host(g.get("base-url"));
            let masked = mask_api_key(&api_key);
            let detail: Vec<&str> = [
                if !host.is_empty() && host != group_name {
                    host.as_str()
                } else {
                    ""
                },
                masked.as_str(),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
            members.push(RoutingMember {
                key: format!("key:{family}:{group_index}:{key_index}"),
                kind: RoutingMemberKind::ApiKey,
                family: family.to_string(),
                name: [group_name.as_str(), host.as_str(), family]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or(family)
                    .to_string(),
                detail: detail.join(" · "),
                priority: integer(effective.get("priority")).unwrap_or(0),
                weights: vec![RoutingWeightSlot {
                    index: 0,
                    weight: integer(k.get("weight")),
                    label: masked.clone(),
                }],
                key_count: 1,
                disabled: excluded.iter().any(|m| m == DISABLE_ALL_MODELS_RULE),
                locked: false,
                prefix: text(effective.get("prefix")),
                excluded_models: excluded,
                model_source: if models.is_empty() {
                    RoutingModelSource::Channel {
                        channel: key_family_channel(family).to_string(),
                    }
                } else {
                    RoutingModelSource::List { models }
                },
                unavailable: false,
                location: RoutingMemberLocation::ApiKey {
                    family: family.to_string(),
                    group_index,
                    key_index,
                    api_key,
                },
            });
        }
    }
    members
}

fn compat_members(raw: &Value) -> Vec<RoutingMember> {
    let mut members = Vec::new();
    for (group_index, group) in read_groups(raw, ROUTING_COMPAT_FAMILY).iter().enumerate() {
        let Some(g) = group.as_object() else { continue };
        let keys: Vec<&Map<String, Value>> = g
            .get("keys")
            .and_then(Value::as_array)
            .map(|k| k.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default();
        let name = text(g.get("name"));
        let models = read_model_ids(g.get("models"));
        members.push(RoutingMember {
            key: format!("compat:{group_index}"),
            kind: RoutingMemberKind::Compat,
            family: ROUTING_COMPAT_FAMILY.into(),
            name: if name.is_empty() {
                format!("#{}", group_index + 1)
            } else {
                name.clone()
            },
            detail: read_host(g.get("base-url")),
            priority: integer(g.get("priority")).unwrap_or(0),
            weights: keys
                .iter()
                .enumerate()
                .map(|(index, k)| {
                    let masked = mask_api_key(&text(k.get("api-key")));
                    RoutingWeightSlot {
                        index,
                        weight: integer(k.get("weight")),
                        label: if masked.is_empty() {
                            format!("#{}", index + 1)
                        } else {
                            masked
                        },
                    }
                })
                .collect(),
            // A keyless provider still schedules once.
            key_count: keys.len().max(1),
            disabled: g.get("disabled") == Some(&Value::Bool(true)),
            locked: false,
            prefix: text(g.get("prefix")),
            excluded_models: Vec::new(),
            model_source: if models.is_empty() {
                RoutingModelSource::None
            } else {
                RoutingModelSource::List { models }
            },
            unavailable: false,
            location: RoutingMemberLocation::Compat { group_index, name },
        });
    }
    members
}

fn credential_member(file: &AuthFileItem) -> Option<RoutingMember> {
    let name = file.name.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let primary = file.display_name();
    let base = AuthFileItem {
        email: None,
        project_id: None,
        ..file.clone()
    }
    .display_name();
    Some(RoutingMember {
        key: format!("cred:{name}"),
        kind: RoutingMemberKind::Credential,
        family: file
            .file_type
            .clone()
            .or_else(|| file.provider.clone())
            .unwrap_or_else(|| "unknown".into()),
        detail: if primary.eq_ignore_ascii_case(&base) {
            String::new()
        } else {
            base
        },
        name: primary.clone(),
        priority: file.priority.unwrap_or(0),
        weights: vec![RoutingWeightSlot {
            index: 0,
            weight: file.weight,
            label: primary,
        }],
        key_count: 1,
        disabled: file.disabled,
        locked: file.runtime_only,
        prefix: file.prefix.clone().unwrap_or_default(),
        excluded_models: Vec::new(),
        model_source: RoutingModelSource::Credential { name: name.clone() },
        unavailable: file.unavailable,
        location: RoutingMemberLocation::Credential { name },
    })
}

/// Every schedulable member of the stored configuration and the credential list.
pub fn build_routing_board(raw: &Value, files: &[AuthFileItem]) -> RoutingBoard {
    let mut members: Vec<RoutingMember> = ROUTING_KEY_FAMILIES
        .iter()
        .flat_map(|family| key_members(raw, family))
        .collect();
    members.extend(compat_members(raw));
    members.extend(files.iter().filter_map(credential_member));
    RoutingBoard {
        members,
        settings: read_routing_settings(raw),
        force_model_prefix: path(raw, &["routing", "force-model-prefix"])
            == Some(&Value::Bool(true)),
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Writing                                                                                      */
/* ------------------------------------------------------------------------------------------ */

/// One `PATCH /credentials/fields` write.
#[derive(Debug, Clone, PartialEq)]
pub struct CredentialWrite {
    pub key: String,
    pub name: String,
    /// `{ priority?, weight? }` with `weight: null` clearing the weight.
    pub fields: Map<String, Value>,
}

pub fn credential_writes(board: &RoutingBoard, plan: &RoutingPlan) -> Vec<CredentialWrite> {
    board
        .members
        .iter()
        .filter_map(|member| {
            let RoutingMemberLocation::Credential { name } = &member.location else {
                return None;
            };
            let mut fields = Map::new();
            if let Some(p) = plan.priorities.get(&member.key) {
                fields.insert("priority".into(), json!(p));
            }
            if let Some(w) = plan.weights.get(&member.key) {
                fields.insert(
                    "weight".into(),
                    w.first()
                        .copied()
                        .flatten()
                        .map_or(Value::Null, |v| json!(v)),
                );
            }
            (!fields.is_empty()).then(|| CredentialWrite {
                key: member.key.clone(),
                name: name.clone(),
                fields,
            })
        })
        .collect()
}

/// Response metadata the backend injects on read and ignores on write.
fn strip_auth_index(value: &mut Map<String, Value>) {
    value.remove("auth_index");
    value.remove("auth-index");
}

fn set_weight(key: &mut Map<String, Value>, weight: Option<i64>) {
    match weight {
        Some(w) => {
            key.insert("weight".into(), json!(w));
        }
        None => {
            key.remove("weight");
        }
    }
}

/// The single `PATCH /config` body for every config-side change, built against the latest
/// document. The backend replaces lists whole, so each touched family is sent complete; a
/// position whose key or provider name no longer matches is a conflict, not a guess.
/// Returns `Ok(None)` when nothing config-side changed.
pub fn build_routing_config_patch(
    latest: &Value,
    board: &RoutingBoard,
    plan: &RoutingPlan,
) -> Result<Option<Value>, ApiError> {
    let mut patch = Map::new();
    let mut routing = Map::new();
    let mut retry = Map::new();
    let s = &plan.settings;
    if let Some(v) = s.strategy {
        routing.insert("strategy".into(), json!(v.as_str()));
    }
    if let Some(v) = s.session_affinity {
        routing.insert("session-affinity".into(), json!(v));
    }
    if let Some(v) = s.request_retry {
        retry.insert("request-retry".into(), json!(v));
    }
    if let Some(v) = s.max_retry_credentials {
        retry.insert("max-retry-credentials".into(), json!(v));
    }
    if !retry.is_empty() {
        routing.insert("retry".into(), Value::Object(retry));
    }
    if !routing.is_empty() {
        patch.insert("routing".into(), Value::Object(routing));
    }

    let mut families: BTreeMap<String, Vec<Map<String, Value>>> = BTreeMap::new();
    fn family_groups<'a>(
        families: &'a mut BTreeMap<String, Vec<Map<String, Value>>>,
        latest: &Value,
        family: &str,
    ) -> Result<&'a mut Vec<Map<String, Value>>, ApiError> {
        if !families.contains_key(family) {
            let groups: Option<Vec<Map<String, Value>>> = read_groups(latest, family)
                .iter()
                .map(|g| g.as_object().cloned())
                .collect();
            families.insert(family.to_string(), groups.ok_or_else(conflict)?);
        }
        families.get_mut(family).ok_or_else(conflict)
    }

    for member in &board.members {
        let priority = plan.priorities.get(&member.key).copied();
        let weights = plan.weights.get(&member.key);
        if priority.is_none() && weights.is_none() {
            continue;
        }
        match &member.location {
            RoutingMemberLocation::ApiKey {
                family,
                group_index,
                key_index,
                api_key,
            } => {
                let groups = family_groups(&mut families, latest, family)?;
                let key = groups
                    .get_mut(*group_index)
                    .and_then(|g| g.get_mut("keys"))
                    .and_then(Value::as_array_mut)
                    .and_then(|k| k.get_mut(*key_index))
                    .and_then(Value::as_object_mut)
                    .ok_or_else(conflict)?;
                if text(key.get("api-key")) != *api_key {
                    return Err(conflict());
                }
                // A key-level priority overrides the group's shared one for this key only.
                if let Some(p) = priority {
                    key.insert("priority".into(), json!(p));
                }
                if let Some(w) = weights {
                    set_weight(key, w.first().copied().flatten());
                }
            }
            RoutingMemberLocation::Compat { group_index, name } => {
                let groups = family_groups(&mut families, latest, ROUTING_COMPAT_FAMILY)?;
                let group = groups.get_mut(*group_index).ok_or_else(conflict)?;
                if text(group.get("name")) != *name {
                    return Err(conflict());
                }
                if let Some(p) = priority {
                    group.insert("priority".into(), json!(p));
                }
                if let Some(w) = weights {
                    let keys = group.get_mut("keys").and_then(Value::as_array_mut);
                    let mut objects: Vec<&mut Map<String, Value>> = keys
                        .map(|k| k.iter_mut().filter_map(Value::as_object_mut).collect())
                        .unwrap_or_default();
                    if objects.len() != member.weights.len() {
                        return Err(conflict());
                    }
                    for (index, key) in objects.iter_mut().enumerate() {
                        set_weight(key, w.get(index).copied().flatten());
                    }
                }
            }
            RoutingMemberLocation::Credential { .. } => {}
        }
    }

    if !families.is_empty() {
        let mut api_keys = Map::new();
        for (family, mut groups) in families {
            for group in &mut groups {
                strip_auth_index(group);
                if let Some(keys) = group.get_mut("keys").and_then(Value::as_array_mut) {
                    keys.iter_mut()
                        .filter_map(Value::as_object_mut)
                        .for_each(strip_auth_index);
                }
            }
            api_keys.insert(
                family,
                Value::Array(groups.into_iter().map(Value::Object).collect()),
            );
        }
        patch.insert("api-keys".into(), Value::Object(api_keys));
    }

    Ok((!patch.is_empty()).then_some(Value::Object(patch)))
}

/* ------------------------------------------------------------------------------------------ */
/* Requests                                                                                     */
/* ------------------------------------------------------------------------------------------ */

/// The three backend operations a save needs; [`ApiClient`] implements it, tests mock it.
#[allow(async_fn_in_trait)]
pub trait RoutingBackend {
    async fn patch_credential_fields(
        &self,
        name: &str,
        fields: &Map<String, Value>,
    ) -> Result<(), ApiError>;
    async fn fetch_raw_config(&self) -> Result<Value, ApiError>;
    async fn patch_config(&self, patch: &Value) -> Result<(), ApiError>;
    /// Connection guard captured when the save starts.
    fn connection_guard(&self) -> Option<ConnectionGuard> {
        None
    }
}

impl RoutingBackend for ApiClient {
    async fn patch_credential_fields(
        &self,
        name: &str,
        fields: &Map<String, Value>,
    ) -> Result<(), ApiError> {
        let mut body = fields.clone();
        body.insert("name".into(), json!(name));
        self.patch_json("/credentials/fields", &Value::Object(body))
            .await
            .map(|_| ())
    }

    async fn fetch_raw_config(&self) -> Result<Value, ApiError> {
        self.get_json("/config").await
    }

    async fn patch_config(&self, patch: &Value) -> Result<(), ApiError> {
        self.patch_json("/config", patch).await.map(|_| ())
    }

    fn connection_guard(&self) -> Option<ConnectionGuard> {
        Some(self.guard())
    }
}

/// Load the board: `GET /config` plus `GET /credentials`.
pub async fn load_routing_board(client: &ApiClient) -> Result<RoutingBoard, ApiError> {
    let raw = client.get_json("/config").await?;
    let files = super::quotas::list_credentials(client).await?;
    Ok(build_routing_board(&raw, &files))
}

/// Save a plan (`routingApi.applyPlan`). Not atomic: the result distinguishes applied, failed
/// and unattempted changes.
pub async fn apply_plan<B: RoutingBackend>(
    backend: &B,
    board: &RoutingBoard,
    plan: &RoutingPlan,
) -> RoutingApplyResult {
    let guard = backend.connection_guard();
    let check = || guard.as_ref().map_or(Ok(()), ConnectionGuard::check);
    let writes = credential_writes(board, plan);
    let credential_keys: BTreeSet<&str> = writes.iter().map(|w| w.key.as_str()).collect();
    let mut config_keys: Vec<String> = plan
        .priorities
        .keys()
        .chain(plan.weights.keys())
        .filter(|k| !credential_keys.contains(k.as_str()))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !plan.settings.is_empty() {
        config_keys.push("settings".into());
    }
    let config_targets = config_keys;
    let mut result = RoutingApplyResult::default();

    for (index, write) in writes.iter().enumerate() {
        let outcome = match check() {
            Ok(()) => {
                backend
                    .patch_credential_fields(&write.name, &write.fields)
                    .await
            }
            Err(e) => Err(e),
        };
        match outcome {
            Ok(()) => result.applied.push(write.key.clone()),
            Err(error) => {
                result.failed = Some(RoutingFailure {
                    key: write.key.clone(),
                    error,
                });
                result.unattempted = writes[index + 1..]
                    .iter()
                    .map(|w| w.key.clone())
                    .chain(config_targets.iter().cloned())
                    .collect();
                return result;
            }
        }
    }

    if config_targets.is_empty() {
        return result;
    }
    let config_outcome = async {
        check()?;
        let latest = backend.fetch_raw_config().await?;
        check()?;
        if let Some(patch) = build_routing_config_patch(&latest, board, plan)? {
            backend.patch_config(&patch).await?;
        }
        Ok::<(), ApiError>(())
    }
    .await;
    match config_outcome {
        Ok(()) => result.applied.extend(config_targets),
        Err(error) => {
            result.failed = Some(RoutingFailure {
                key: "config".into(),
                error,
            });
            result.unattempted = config_targets;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::block_on;
    use crate::api::types::RoutingSettingsPatch;
    use std::cell::RefCell;

    fn config() -> Value {
        json!({
            "routing": {"strategy": "WRR", "session-affinity": true,
                        "retry": {"request-retry": "2", "max-retry-credentials": -1}},
            "api-keys": {
                "codex": [{"name": "main", "base-url": "https://api.example.com/v1", "priority": 1,
                           "keys": [{"api-key": "sk-abcdef123456", "auth-index": "x"},
                                    {"api-key": "sk-zz", "priority": 5, "weight": 3}]}],
                "openai-compatibility": [{"name": "router", "keys": [{"api-key": "k1"}, {"api-key": "k2"}],
                                          "models": [{"name": "a", "alias": "A"}, {"name": "b"}, {"name": "a2", "alias": "a"}]}]
            }
        })
    }

    fn files() -> Vec<AuthFileItem> {
        vec![
            AuthFileItem {
                name: "c1.json".into(),
                email: Some("x@y".into()),
                priority: Some(2),
                ..Default::default()
            },
            AuthFileItem {
                name: "c2.json".into(),
                runtime_only: true,
                ..Default::default()
            },
        ]
    }

    #[test]
    fn builds_board() {
        let board = build_routing_board(&config(), &files());
        assert_eq!(board.settings.strategy, RoutingStrategy::WeightedRoundRobin);
        assert!(board.settings.session_affinity);
        assert_eq!(board.settings.request_retry, 2);
        assert_eq!(board.settings.max_retry_credentials, 0);
        let keys: Vec<&str> = board.members.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "key:codex:0:0",
                "key:codex:0:1",
                "compat:0",
                "cred:c1.json",
                "cred:c2.json"
            ]
        );
        let k0 = &board.members[0];
        assert_eq!(k0.priority, 1);
        assert_eq!(k0.detail, "api.example.com · sk******56");
        assert_eq!(
            k0.model_source,
            RoutingModelSource::Channel {
                channel: "codex".into()
            }
        );
        assert_eq!(board.members[1].priority, 5);
        assert_eq!(board.members[1].weights[0].weight, Some(3));
        let compat = &board.members[2];
        assert_eq!(compat.key_count, 2);
        assert_eq!(
            compat.model_source,
            RoutingModelSource::List {
                models: vec!["A".into(), "b".into()]
            }
        );
        assert_eq!(board.members[3].name, "x@y");
        assert_eq!(board.members[3].detail, "c1");
        assert!(board.members[4].locked);
        assert_eq!(mask_api_key("abc"), "a********c");
    }

    #[test]
    fn config_patch_sends_whole_families_and_detects_conflicts() {
        let board = build_routing_board(&config(), &files());
        let mut plan = RoutingPlan::default();
        plan.priorities.insert("key:codex:0:0".into(), 9);
        plan.weights.insert("compat:0".into(), vec![Some(2), None]);
        plan.settings = RoutingSettingsPatch {
            strategy: Some(RoutingStrategy::FillFirst),
            request_retry: Some(1),
            ..Default::default()
        };
        let patch = build_routing_config_patch(&config(), &board, &plan)
            .unwrap()
            .unwrap();
        assert_eq!(patch["routing"]["strategy"], "fill-first");
        assert_eq!(patch["routing"]["retry"]["request-retry"], 1);
        let codex = &patch["api-keys"]["codex"][0];
        assert_eq!(codex["keys"][0]["priority"], 9);
        assert!(
            codex["keys"][0].get("auth-index").is_none(),
            "auth index stripped"
        );
        assert_eq!(
            codex["keys"][1]["weight"], 3,
            "untouched keys are sent unchanged"
        );
        assert_eq!(
            patch["api-keys"]["openai-compatibility"][0]["keys"][0]["weight"],
            2
        );

        let mut moved = config();
        moved["api-keys"]["codex"][0]["keys"][0]["api-key"] = json!("sk-other");
        assert!(matches!(
            build_routing_config_patch(&moved, &board, &plan),
            Err(ApiError::Conflict(_))
        ));
        assert_eq!(
            build_routing_config_patch(&config(), &board, &RoutingPlan::default()).unwrap(),
            None
        );
    }

    #[derive(Default)]
    struct Mock {
        fail_credential: Option<String>,
        fail_config: bool,
        calls: RefCell<Vec<String>>,
    }

    impl RoutingBackend for Mock {
        async fn patch_credential_fields(
            &self,
            name: &str,
            fields: &Map<String, Value>,
        ) -> Result<(), ApiError> {
            self.calls
                .borrow_mut()
                .push(format!("cred:{name}:{}", Value::Object(fields.clone())));
            if self.fail_credential.as_deref() == Some(name) {
                return Err(ApiError::Network("down".into()));
            }
            Ok(())
        }
        async fn fetch_raw_config(&self) -> Result<Value, ApiError> {
            self.calls.borrow_mut().push("get-config".into());
            Ok(config())
        }
        async fn patch_config(&self, _patch: &Value) -> Result<(), ApiError> {
            self.calls.borrow_mut().push("patch-config".into());
            if self.fail_config {
                return Err(ApiError::Http {
                    status: 500,
                    message: "boom".into(),
                    api_code: None,
                    body: String::new(),
                });
            }
            Ok(())
        }
    }

    fn mixed_plan() -> RoutingPlan {
        let mut plan = RoutingPlan::default();
        plan.priorities.insert("cred:c1.json".into(), 4);
        plan.weights.insert("cred:c2.json".into(), vec![None]);
        plan.priorities.insert("key:codex:0:1".into(), 7);
        plan.settings.session_affinity = Some(false);
        plan
    }

    #[test]
    fn apply_plan_success_applies_everything() {
        let board = build_routing_board(&config(), &files());
        let mock = Mock::default();
        let result = block_on(apply_plan(&mock, &board, &mixed_plan()));
        assert!(result.is_complete());
        assert_eq!(
            result.applied,
            vec!["cred:c1.json", "cred:c2.json", "key:codex:0:1", "settings"]
        );
        let calls = mock.calls.borrow();
        assert_eq!(calls[0], r#"cred:c1.json:{"priority":4}"#);
        assert_eq!(calls[1], r#"cred:c2.json:{"weight":null}"#);
        assert_eq!(&calls[2..], ["get-config", "patch-config"]);
    }

    #[test]
    fn apply_plan_credential_failure_skips_the_rest() {
        let board = build_routing_board(&config(), &files());
        let mock = Mock {
            fail_credential: Some("c1.json".into()),
            ..Default::default()
        };
        let result = block_on(apply_plan(&mock, &board, &mixed_plan()));
        assert!(result.applied.is_empty());
        assert_eq!(result.failed.as_ref().unwrap().key, "cred:c1.json");
        assert_eq!(
            result.unattempted,
            vec!["cred:c2.json", "key:codex:0:1", "settings"]
        );
        assert_eq!(
            mock.calls.borrow().len(),
            1,
            "nothing after the failure is sent"
        );
    }

    #[test]
    fn apply_plan_config_failure_keeps_credential_writes() {
        let board = build_routing_board(&config(), &files());
        let mock = Mock {
            fail_config: true,
            ..Default::default()
        };
        let result = block_on(apply_plan(&mock, &board, &mixed_plan()));
        assert_eq!(result.applied, vec!["cred:c1.json", "cred:c2.json"]);
        let failure = result.failed.unwrap();
        assert_eq!(failure.key, "config");
        assert_eq!(failure.error.status(), Some(500));
        assert_eq!(result.unattempted, vec!["key:codex:0:1", "settings"]);
    }

    #[test]
    fn apply_plan_stale_connection_sends_nothing() {
        let board = build_routing_board(&config(), &files());
        let mut client = ApiClient::new("h:1", "k");
        let pinned = client.clone();
        client.set_config("h:2", "k", None);
        let result = block_on(apply_plan(&pinned, &board, &mixed_plan()));
        let failure = result.failed.unwrap();
        assert_eq!(failure.key, "cred:c1.json");
        assert!(failure.error.is_stale());
        assert_eq!(result.unattempted.len(), 3);
    }
}
