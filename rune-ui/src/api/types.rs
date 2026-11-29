//! Normalized, UI-facing data models. Raw backend field names are handled by the domain
//! modules; views only see these types.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::http::ApiError;

/* ------------------------------------------------------------------------------------------ */
/* Server                                                                                       */
/* ------------------------------------------------------------------------------------------ */

/// Version/build/plugin metadata from `X-CPA-*` / `X-Server-*` response headers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerMeta {
    pub version: Option<String>,
    pub build_date: Option<String>,
    /// `None` until the backend sends `X-CPA-Support-Plugin`.
    pub supports_plugin: Option<bool>,
}

/// `GET /server/latest-version`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LatestVersionInfo {
    pub latest_version: Option<String>,
    pub current_version: Option<String>,
    pub update_available: Option<bool>,
    pub release_url: Option<String>,
    /// The complete response, for fields this layer does not model.
    pub raw: serde_json::Value,
}

/* ------------------------------------------------------------------------------------------ */
/* Usage history                                                                                */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageGroupBy {
    #[default]
    Client,
    Provider,
    Model,
    Account,
}

impl UsageGroupBy {
    pub const ALL: [UsageGroupBy; 4] = [Self::Client, Self::Provider, Self::Model, Self::Account];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Provider => "provider",
            Self::Model => "model",
            Self::Account => "account",
        }
    }

    /// Unknown values group by client, as the backend does.
    pub fn parse(value: &str) -> Self {
        match value {
            "provider" => Self::Provider,
            "model" => Self::Model,
            "account" => Self::Account,
            _ => Self::Client,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageBucket {
    #[default]
    Day,
    Hour,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageTotals {
    pub tokens: f64,
    pub uncached_input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
    pub reasoning: f64,
    pub requests: f64,
    pub failed: f64,
    pub sessions: f64,
    pub cost: f64,
    pub cache_savings: f64,
    pub unpriced_tokens: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageModelSummary {
    pub model: String,
    pub tokens: f64,
    pub requests: f64,
    pub cost: f64,
    pub unpriced: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageGroupSummary {
    pub key: String,
    pub totals: UsageTotals,
    pub share: f64,
    pub models: Vec<UsageModelSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageTypeSeries {
    pub input: Vec<f64>,
    pub cache_read: Vec<f64>,
    pub cache_write: Vec<f64>,
    pub output: Vec<f64>,
}

/// Per-bucket latency percentiles. Not emitted by current backends; present when a future
/// backend adds `series.latency`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageLatencySeries {
    pub p50_ms: Vec<f64>,
    pub p95_ms: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageSeries {
    /// Bucket start times in unix milliseconds.
    pub buckets: Vec<i64>,
    /// Token totals per bucket, keyed by group.
    pub groups: BTreeMap<String, Vec<f64>>,
    /// Estimated cost per bucket, keyed by group.
    pub cost: BTreeMap<String, Vec<f64>>,
    pub types: UsageTypeSeries,
    pub requests: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency: Option<UsageLatencySeries>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageSummary {
    pub from: i64,
    pub to: i64,
    pub group_by: UsageGroupBy,
    pub bucket: UsageBucket,
    pub totals: UsageTotals,
    pub groups: Vec<UsageGroupSummary>,
    pub series: UsageSeries,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageHistoryResult {
    pub enabled: bool,
    pub summary: Option<UsageSummary>,
}

/* ------------------------------------------------------------------------------------------ */
/* Logs                                                                                         */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

/// A structured view of one raw log line. Fields are `None` when the line does not carry them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Monotonic id assigned by the ring buffer (0 when parsed standalone).
    pub id: u64,
    pub raw: String,
    pub timestamp: Option<String>,
    pub level: Option<LogLevel>,
    pub source: Option<String>,
    pub request_id: Option<String>,
    pub status: Option<u16>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub ip: Option<String>,
    /// Latency as written (`1.234ms`).
    pub latency: Option<String>,
    pub latency_ms: Option<f64>,
    pub model: Option<String>,
    pub client: Option<String>,
    pub account: Option<String>,
    pub provider: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LogsResponse {
    pub lines: Vec<String>,
    /// `latest-timestamp` (unix seconds) when positive.
    pub latest_after: Option<i64>,
    /// `Some("")` explicitly clears the previous cursor after a reset.
    pub next_cursor: Option<String>,
    pub cursor_reset: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ErrorLogFile {
    pub name: String,
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified: Option<i64>,
}

/* ------------------------------------------------------------------------------------------ */
/* Credentials and quota                                                                        */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AuthFileCooldown {
    /// `model` or `credential`.
    pub scope: String,
    pub model_key: Option<String>,
    pub reason: String,
    pub retry_at: String,
    pub remaining_seconds: i64,
    pub backoff_level: Option<i64>,
    pub http_status: Option<u16>,
}

/// One credential from `GET /credentials`. Account fields are intentionally not modelled:
/// API-key credentials may expose the key through them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AuthFileItem {
    pub name: String,
    pub auth_index: Option<String>,
    pub file_type: Option<String>,
    pub provider: Option<String>,
    pub email: Option<String>,
    pub project_id: Option<String>,
    pub size: Option<u64>,
    pub disabled: bool,
    pub unavailable: bool,
    pub runtime_only: bool,
    pub status: Option<String>,
    pub status_message: Option<String>,
    pub last_refresh: Option<String>,
    /// Unix milliseconds.
    pub modified: Option<i64>,
    pub priority: Option<i64>,
    pub weight: Option<i64>,
    pub prefix: Option<String>,
    pub note: Option<String>,
    pub supports_quota: bool,
    pub quota_provider: Option<String>,
    pub quota_plugin_id: Option<String>,
    /// Non-secret Codex claims from `id_token` / metadata (used for `Chatgpt-Account-Id` header).
    #[serde(default)]
    pub chatgpt_account_id: Option<String>,
    /// Non-secret plan hint from `id_token` / metadata (e.g., Codex plan_type).
    #[serde(default)]
    pub plan_type: Option<String>,
    /// Non-secret user/subject identifier (used by xAI `x-userid` header).
    #[serde(default)]
    pub user_id: Option<String>,
    /// Whether the credential is marked as using the official paid API (used by xAI).
    #[serde(default)]
    pub using_api: bool,
    pub success_count: Option<u64>,
    pub failure_count: Option<u64>,
    /// `None`: runtime state unknown (older server); `Some([])`: known, nothing cooling.
    pub cooldowns: Option<Vec<AuthFileCooldown>>,
    pub observed_at: Option<String>,
    /// Request strip, oldest first: one entry per non-idle `recent_requests` bucket, `true` when
    /// the bucket had no failures. Empty when the backend sends no buckets.
    #[serde(default)]
    pub recent_requests: Vec<bool>,
    /// The raw `recent_requests` buckets (idle ones included), for strips that show empty slots.
    #[serde(default)]
    pub recent_request_buckets: Vec<RecentRequestBucket>,
}

/// One `recent_requests` bucket of a credential (`coreauth.RecentRequestBucket`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentRequestBucket {
    pub time: Option<String>,
    pub success: u64,
    pub failed: u64,
}

impl RecentRequestBucket {
    pub fn is_idle(&self) -> bool {
        self.success == 0 && self.failed == 0
    }
}

impl AuthFileItem {
    /// Display identity: email, then project, then the file name without `.json`.
    pub fn display_name(&self) -> String {
        if let Some(e) = self.email.as_ref().filter(|s| !s.is_empty()) {
            return e.clone();
        }
        if let Some(p) = self.project_id.as_ref().filter(|s| !s.is_empty()) {
            return p.clone();
        }
        let n = &self.name;
        if n.len() > 5 && n.to_ascii_lowercase().ends_with(".json") {
            n[..n.len() - 5].to_string()
        } else {
            n.clone()
        }
    }

    pub fn provider_key(&self) -> String {
        self.file_type
            .clone()
            .or_else(|| self.provider.clone())
            .unwrap_or_else(|| "unknown".into())
            .to_ascii_lowercase()
    }
}

/// One quota window of a credential.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaBucket {
    pub id: String,
    pub label: String,
    pub group: Option<String>,
    pub window: Option<String>,
    /// 0.0 ..= 1.0
    pub remaining_fraction: f64,
    pub reset_time: Option<String>,
    pub reset_at_ms: Option<i64>,
    /// Optional explicit status text (e.g. "42 / 50 (84% remaining)", "$12.50 / $50.00", "Chat OK").
    #[serde(default)]
    pub status_text: Option<String>,
    /// Optional explicit reset readout.
    #[serde(default)]
    pub reset_label: Option<String>,
}

/// Quota state of one credential at `fetched_at_ms`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    pub credential: String,
    pub auth_index: Option<String>,
    pub provider: String,
    pub plugin_id: Option<String>,
    pub buckets: Vec<QuotaBucket>,
    pub fetched_at_ms: i64,
    pub error: Option<String>,
    /// Plan / tier from the plugin payload (`subscription.plan`, `subscription.tierName`, `plan`).
    #[serde(default)]
    pub plan: Option<String>,
    /// Extra-usage state when the payload reports one (`extra_usage.is_enabled` and friends).
    #[serde(default)]
    pub extra_usage_status: Option<String>,
    /// Extra-usage detail: the payload's own detail text, else its `summary` metrics.
    #[serde(default)]
    pub extra_usage_detail: Option<String>,
}

/* ------------------------------------------------------------------------------------------ */
/* Providers                                                                                    */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderBrand {
    Gemini,
    Interactions,
    Codex,
    Meta,
    Xai,
    Claude,
    Vertex,
    OpenaiCompatibility,
    ApikeyFun,
    #[serde(rename = "fennoAI")]
    FennoAi,
    QiniuCloud,
    AiCodeMirror,
    Kimi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SheetSize {
    Md,
    Lg,
    Xl,
}

/// Provider UI capabilities (`src/features/providers/descriptors.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProviderDescriptor {
    pub id: ProviderBrand,
    pub supports_name: bool,
    pub supports_api_key: bool,
    pub supports_disabled: bool,
    pub supports_base_url: bool,
    pub base_url_required: bool,
    pub supports_proxy_url: bool,
    pub supports_prefix: bool,
    pub supports_models: bool,
    pub supports_headers: bool,
    pub supports_excluded_models: bool,
    pub supports_priority: bool,
    pub supports_request_scoped_errors: bool,
    pub supports_test_model: bool,
    pub supports_websockets: bool,
    pub supports_cloak: bool,
    pub supports_api_key_entries: bool,
    pub sheet_size: SheetSize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderModel {
    pub name: String,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderKeyEntry {
    pub api_key: String,
    pub priority: Option<i64>,
    pub weight: Option<i64>,
    pub proxy_url: Option<String>,
    /// Remaining key fields (v8 names), preserved for round trips.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// One group of `api-keys.<family>` in the v8 config.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderEntry {
    /// v8 family: `gemini`, `codex`, ..., `openai-compatibility`.
    pub family: String,
    pub group_index: usize,
    pub name: String,
    pub base_url: Option<String>,
    pub prefix: Option<String>,
    pub priority: Option<i64>,
    pub disabled: bool,
    pub proxy_url: Option<String>,
    pub keys: Vec<ProviderKeyEntry>,
    pub models: Vec<ProviderModel>,
    pub headers: BTreeMap<String, String>,
    pub excluded_models: Vec<String>,
    /// Remaining group fields (v8 names), preserved for round trips.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl ProviderEntry {
    /// Stable identity across documents: family plus group name (or index when unnamed).
    pub fn identity(&self) -> String {
        if self.name.is_empty() {
            format!("{}#{}", self.family, self.group_index)
        } else {
            format!("{}:{}", self.family, self.name)
        }
    }
}

/// `GET /oauth/auth-url`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthStart {
    pub url: String,
    pub state: Option<String>,
    pub user_code: Option<String>,
    pub flow: Option<String>,
    pub expires_in: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OAuthStatus {
    Ok,
    Wait,
    Error(String),
}

/* ------------------------------------------------------------------------------------------ */
/* Routing                                                                                      */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoutingStrategy {
    #[default]
    RoundRobin,
    WeightedRoundRobin,
    FillFirst,
}

impl RoutingStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RoundRobin => "round-robin",
            Self::WeightedRoundRobin => "weighted-round-robin",
            Self::FillFirst => "fill-first",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingSettings {
    pub strategy: RoutingStrategy,
    pub session_affinity: bool,
    pub request_retry: i64,
    /// 0 tries every available credential.
    pub max_retry_credentials: i64,
}

/// Changed settings only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingSettingsPatch {
    pub strategy: Option<RoutingStrategy>,
    pub session_affinity: Option<bool>,
    pub request_retry: Option<i64>,
    pub max_retry_credentials: Option<i64>,
}

impl RoutingSettingsPatch {
    pub fn is_empty(&self) -> bool {
        self.strategy.is_none()
            && self.session_affinity.is_none()
            && self.request_retry.is_none()
            && self.max_retry_credentials.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RoutingMemberKind {
    ApiKey,
    Compat,
    Credential,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RoutingMemberLocation {
    /// Identity check before writing: positions are only valid for the document they came from.
    ApiKey {
        family: String,
        group_index: usize,
        key_index: usize,
        api_key: String,
    },
    Compat {
        group_index: usize,
        name: String,
    },
    Credential {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RoutingModelSource {
    List { models: Vec<String> },
    Channel { channel: String },
    Credential { name: String },
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingWeightSlot {
    pub index: usize,
    /// Absent weight: CPA runs the key as 1.
    pub weight: Option<i64>,
    /// Masked key or credential label, for display only.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingMember {
    pub key: String,
    pub kind: RoutingMemberKind,
    pub family: String,
    pub name: String,
    pub detail: String,
    pub priority: i64,
    pub weights: Vec<RoutingWeightSlot>,
    pub key_count: usize,
    pub disabled: bool,
    /// Runtime-only credentials have no file to store a priority in.
    pub locked: bool,
    pub prefix: String,
    pub excluded_models: Vec<String>,
    pub model_source: RoutingModelSource,
    pub unavailable: bool,
    pub location: RoutingMemberLocation,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RoutingBoard {
    pub members: Vec<RoutingMember>,
    pub settings: RoutingSettings,
    pub force_model_prefix: bool,
}

/// Changes to write: per member key, a new priority and/or one weight per slot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingPlan {
    pub priorities: BTreeMap<String, i64>,
    pub weights: BTreeMap<String, Vec<Option<i64>>>,
    pub settings: RoutingSettingsPatch,
}

impl RoutingPlan {
    pub fn is_empty(&self) -> bool {
        self.priorities.is_empty() && self.weights.is_empty() && self.settings.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutingFailure {
    /// A member key, or `config` for the configuration patch.
    pub key: String,
    pub error: ApiError,
}

/// Non-atomic save outcome: what was written, the first failure, and what never ran.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoutingApplyResult {
    /// Member keys (and `settings`) whose changes were written.
    pub applied: Vec<String>,
    pub failed: Option<RoutingFailure>,
    /// Writes skipped because an earlier one failed.
    pub unattempted: Vec<String>,
}

impl RoutingApplyResult {
    pub fn is_complete(&self) -> bool {
        self.failed.is_none() && self.unattempted.is_empty()
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Config, models, plugins                                                                      */
/* ------------------------------------------------------------------------------------------ */

/// The stored v8 configuration document, unnormalized.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigDocument {
    pub value: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

impl ConfigDocument {
    pub fn new(value: serde_json::Value) -> Self {
        Self { value, etag: None }
    }

    pub fn get(&self, path: &[&str]) -> Option<&serde_json::Value> {
        super::json::path(&self.value, path)
    }

    /// Read a `/`-separated config path, e.g. `routing/strategy`.
    pub fn get_slash(&self, path: &str) -> Option<&serde_json::Value> {
        let keys: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        self.get(&keys)
    }
}

/// One model from `/v1/models` or a credential/channel model list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelEntry {
    pub id: String,
    pub owned_by: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginMenu {
    /// Backend-declared path; used as-is.
    pub path: String,
    pub menu: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfigField {
    pub name: String,
    pub field_type: String,
    pub enum_values: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginEntry {
    pub id: String,
    pub path: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub configured: bool,
    pub registered: bool,
    pub enabled: bool,
    pub effective_enabled: bool,
    pub supports_oauth: bool,
    pub oauth_providers: Vec<String>,
    pub supports_quota: bool,
    pub quota_provider: Option<String>,
    pub logo: String,
    pub config_fields: Vec<PluginConfigField>,
    pub menus: Vec<PluginMenu>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginList {
    pub plugins_enabled: bool,
    pub plugins_dir: String,
    pub plugins: Vec<PluginEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginStoreEntry {
    pub id: String,
    pub store_id: String,
    pub source_id: String,
    pub source_name: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    pub install_type: String,
    pub installed: bool,
    pub installed_version: String,
    pub enabled: bool,
    pub update_available: bool,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginStore {
    pub plugins_enabled: bool,
    pub plugins_dir: String,
    pub source_errors: Vec<String>,
    pub plugins: Vec<PluginStoreEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginInstallResult {
    pub status: String,
    pub id: String,
    pub version: String,
    pub source_id: String,
    pub plugins_enabled: bool,
    pub restart_required: bool,
}
