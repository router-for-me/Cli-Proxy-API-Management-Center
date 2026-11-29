//! Management API client: URL building, bearer auth, error normalization, response-header
//! metadata, unauthorized signalling and connection-revision stale-response guards.
//!
//! Mirrors `src/services/api/client.ts`. Differences that follow from Rust:
//! - Events (`unauthorized`, `server-version-update`, `server-plugin-support-update`) are queued
//!   on the shared client state and drained by the UI with [`ApiClient::drain_events`] instead of
//!   being dispatched on `window`.
//! - Every clone of a client is pinned to the connection it was configured with (the TS
//!   `captureConnection`). After [`ApiClient::set_config`] changes the base URL or key, requests
//!   from older clones fail with [`ApiError::StaleConnection`] before they are sent, and responses
//!   that arrive after the switch are dropped with the same error and emit no events.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::types::ServerMeta;

pub const MANAGEMENT_API_PREFIX: &str = "/v8/management";
pub const REQUEST_TIMEOUT_MS: u64 = 30_000;
pub const LOGS_TIMEOUT_MS: u64 = 60_000;
pub const USAGE_HISTORY_TIMEOUT_MS: u64 = 30_000;
pub const LONG_OPERATION_TIMEOUT_MS: u64 = 300_000;
const LEGACY_PROBE_TIMEOUT_MS: u64 = 3_000;

const CPA_VERSION_HEADER_KEYS: &[&str] = &["x-cpa-version"];
const CPA_BUILD_DATE_HEADER_KEYS: &[&str] = &["x-cpa-build-date"];
const CPA_SUPPORT_PLUGIN_HEADER_KEYS: &[&str] = &["x-cpa-support-plugin"];
const VERSION_HEADER_KEYS: &[&str] = &["x-cpa-version", "x-server-version"];
const BUILD_DATE_HEADER_KEYS: &[&str] = &["x-cpa-build-date", "x-server-build-date"];

/// Response headers the transports keep. Browsers only expose these when the backend lists them
/// in `Access-Control-Expose-Headers`; same-origin hosting (management.html) always sees them.
pub const TRACKED_RESPONSE_HEADERS: &[&str] = &[
    "x-cpa-version",
    "x-server-version",
    "x-cpa-build-date",
    "x-server-build-date",
    "x-cpa-support-plugin",
    "content-type",
    "content-disposition",
    "etag",
];

/* ------------------------------------------------------------------------------------------ */
/* Errors                                                                                       */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ApiError {
    /// Non-2xx response. `message` and `api_code` follow `apiError.ts`.
    #[error("{message}")]
    Http {
        status: u16,
        message: String,
        api_code: Option<String>,
        body: String,
    },
    #[error("network error: {0}")]
    Network(String),
    #[error("failed to decode response: {0}")]
    Decode(String),
    /// The connection changed while the request was pending (or before it was sent).
    #[error("the management connection changed")]
    StaleConnection,
    #[error("no management connection is configured")]
    NotConfigured,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// Diagnostic only: the backend answers v0 management but not v8.
    #[error("the backend supports v0 management but not v8 management; update CLI Proxy API")]
    LegacyBackend,
    #[error("this backend does not support plugins")]
    PluginsUnsupported,
    /// A read-modify-write found a document that no longer matches what was loaded.
    #[error("{0}")]
    Conflict(String),
}

impl ApiError {
    pub fn status(&self) -> Option<u16> {
        match self {
            ApiError::Http { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub fn api_code(&self) -> Option<&str> {
        match self {
            ApiError::Http { api_code, .. } => api_code.as_deref(),
            _ => None,
        }
    }

    pub fn is_unauthorized(&self) -> bool {
        self.status() == Some(401)
    }

    /// Views should silently drop results that fail this way.
    pub fn is_stale(&self) -> bool {
        matches!(self, ApiError::StaleConnection)
    }

    /// An absent persisted config field (`isMissingConfigValue`), not a missing route.
    pub fn is_missing_config_value(&self) -> bool {
        self.status() == Some(404) && self.api_code() == Some("not_found")
    }
}

/// Parse the Management API error envelope (`parseApiErrorResponse` in `apiError.ts`).
///
/// Newer endpoints use `error` as a machine-readable code and `message` as the detail; older
/// ones put the only useful text in `error`.
pub fn parse_api_error_response(body: &str, fallback: &str) -> (String, Option<String>) {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let Some(Value::Object(record)) = parsed else {
        let text = match &parsed {
            Some(Value::String(s)) => s.trim().to_string(),
            None => body.trim().to_string(),
            _ => String::new(),
        };
        let message = [text.as_str(), fallback.trim()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or("Request failed")
            .to_string();
        return (message, None);
    };
    let read = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    };
    let error_value = record.get("error");
    let string_error = read(error_value);
    let error_record = error_value.and_then(Value::as_object);
    let record_code = read(error_record.and_then(|r| r.get("code")));
    let api_code = [string_error.clone(), record_code]
        .into_iter()
        .find(|s| !s.is_empty());
    let message = [
        read(record.get("message")),
        read(error_record.and_then(|r| r.get("message"))),
        string_error,
        fallback.trim().to_string(),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or_else(|| "Request failed".to_string());
    (message, api_code)
}

/* ------------------------------------------------------------------------------------------ */
/* URLs                                                                                         */
/* ------------------------------------------------------------------------------------------ */

/// `normalizeApiBase`: trim, drop trailing slashes and a `/v8/management` suffix, default to
/// `http://` when no scheme is given.
pub fn normalize_api_base(input: &str) -> String {
    let mut base = input.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        return String::new();
    }
    let lower = base.to_ascii_lowercase();
    if lower.ends_with(MANAGEMENT_API_PREFIX) {
        base.truncate(base.len() - MANAGEMENT_API_PREFIX.len());
        base = base.trim_end_matches('/').to_string();
    }
    let lower = base.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        base = format!("http://{base}");
    }
    base
}

/// Encode `key=value` pairs; `None` values are skipped.
pub fn build_query(params: &[(&str, Option<String>)]) -> String {
    let parts: Vec<String> = params
        .iter()
        .filter_map(|(k, v)| {
            v.as_ref()
                .map(|v| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        })
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

/// Append `path` under `base`. Leading slashes (and backslashes, which browsers treat as
/// slashes in special URLs) are collapsed into exactly one separator, so a protocol-relative
/// `//evil.example/x` can never become a new authority and leave `base`.
fn join_path(base: &str, path: &str) -> String {
    let path = path.trim().trim_start_matches(['/', '\\']);
    if path.is_empty() {
        return base.to_string();
    }
    format!("{base}/{path}")
}

/// Where a request is addressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Relative to `/v8/management` (the default). A path that already carries the prefix is
    /// not prefixed twice.
    Management(String),
    /// Relative to the server root: `/v1/models` and backend-declared plugin paths.
    Root(String),
    /// A complete URL (for example a plugin resource on another origin).
    Absolute(String),
}

/// Build the URL for a target against a normalized base.
pub fn resolve_url(api_base: &str, target: &Target) -> String {
    let base = normalize_api_base(api_base);
    match target {
        Target::Management(path) => {
            let p = path.trim();
            if p.to_ascii_lowercase().starts_with(MANAGEMENT_API_PREFIX) {
                join_path(&base, p)
            } else {
                join_path(&format!("{base}{MANAGEMENT_API_PREFIX}"), p)
            }
        }
        Target::Root(path) => join_path(&base, path),
        Target::Absolute(url) => url.trim().to_string(),
    }
}

/// Percent-encode one path segment (`encodeURIComponent`).
pub fn encode_segment(segment: &str) -> String {
    urlencoding::encode(segment).into_owned()
}

/* ------------------------------------------------------------------------------------------ */
/* Requests and responses                                                                       */
/* ------------------------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestBody {
    pub content_type: String,
    pub content: String,
}

impl RequestBody {
    pub fn json(value: &impl Serialize) -> Result<Self, ApiError> {
        Ok(Self {
            content_type: "application/json".into(),
            content: serde_json::to_string(value)
                .map_err(|e| ApiError::InvalidInput(e.to_string()))?,
        })
    }

    pub fn text(content_type: &str, content: impl Into<String>) -> Self {
        Self {
            content_type: content_type.into(),
            content: content.into(),
        }
    }

    /// `multipart/form-data` with text file parts (credential JSON files are text). Built by
    /// hand so both transports share it without a `FormData` binding.
    pub fn multipart_files(field: &str, files: &[(String, String)]) -> Self {
        let boundary = format!("----cpamc{:016x}", now_ms() as u64 ^ 0x5bd1_e995_u64);
        let mut content = String::new();
        for (name, data) in files {
            let safe_name = name.replace(['"', '\r', '\n'], "_");
            content.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; \
                 filename=\"{safe_name}\"\r\nContent-Type: application/json\r\n\r\n{data}\r\n"
            ));
        }
        content.push_str(&format!("--{boundary}--\r\n"));
        Self {
            content_type: format!("multipart/form-data; boundary={boundary}"),
            content,
        }
    }
}

/// Header names whose values never appear in `Debug` output.
const SECRET_HEADER_NAMES: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "x-goog-api-key",
    "x-management-key",
    "cookie",
];

fn is_secret_header(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    SECRET_HEADER_NAMES.contains(&name.as_str())
        || name.ends_with("-authorization")
        || name.ends_with("-api-key")
        || name.ends_with("-management-key")
}

/// `Debug` view of headers with credential values replaced.
struct RedactedHeaders<'a>(&'a [(String, String)]);

impl std::fmt::Debug for RedactedHeaders<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(k, v)| {
                if is_secret_header(k) {
                    (k.as_str(), "<redacted>")
                } else {
                    (k.as_str(), v.as_str())
                }
            }))
            .finish()
    }
}

/// One request through [`ApiClient::send`].
#[derive(Clone, PartialEq)]
pub struct ApiRequest {
    pub method: Method,
    pub target: Target,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Option<RequestBody>,
    pub timeout_ms: Option<u64>,
    /// Attach the management bearer token (default). Off for `/v1/models` with a client key.
    pub management_auth: bool,
}

impl std::fmt::Debug for ApiRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiRequest")
            .field("method", &self.method)
            .field("target", &self.target)
            .field("query", &self.query)
            .field("headers", &RedactedHeaders(&self.headers))
            .field("body", &self.body)
            .field("timeout_ms", &self.timeout_ms)
            .field("management_auth", &self.management_auth)
            .finish()
    }
}

impl ApiRequest {
    /// Only management-API requests carry the management key and drive session state
    /// (logout on 401, server metadata). `/v1/models`, plugin resources and absolute URLs never do.
    pub fn is_management(&self) -> bool {
        self.management_auth && matches!(self.target, Target::Management(_))
    }

    pub fn new(method: Method, target: Target) -> Self {
        Self {
            method,
            target,
            query: Vec::new(),
            headers: Vec::new(),
            body: None,
            timeout_ms: None,
            management_auth: true,
        }
    }
    pub fn get(path: &str) -> Self {
        Self::new(Method::Get, Target::Management(path.into()))
    }
    pub fn post(path: &str) -> Self {
        Self::new(Method::Post, Target::Management(path.into()))
    }
    pub fn put(path: &str) -> Self {
        Self::new(Method::Put, Target::Management(path.into()))
    }
    pub fn patch(path: &str) -> Self {
        Self::new(Method::Patch, Target::Management(path.into()))
    }
    pub fn delete(path: &str) -> Self {
        Self::new(Method::Delete, Target::Management(path.into()))
    }
    pub fn query(mut self, key: &str, value: impl ToString) -> Self {
        self.query.push((key.into(), value.to_string()));
        self
    }
    pub fn query_opt(self, key: &str, value: Option<impl ToString>) -> Self {
        match value {
            Some(v) => self.query(key, v),
            None => self,
        }
    }
    pub fn header(mut self, key: &str, value: impl Into<String>) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }
    pub fn json(mut self, value: &impl Serialize) -> Result<Self, ApiError> {
        self.body = Some(RequestBody::json(value)?);
        Ok(self)
    }
    pub fn body(mut self, body: RequestBody) -> Self {
        self.body = Some(body);
        self
    }
    pub fn timeout(mut self, ms: u64) -> Self {
        self.timeout_ms = Some(ms);
        self
    }
    pub fn without_management_auth(mut self) -> Self {
        self.management_auth = false;
        self
    }
}

/// Transport-level request (already resolved).
#[derive(Clone, PartialEq)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<RequestBody>,
    pub timeout_ms: u64,
    pub follow_redirects: bool,
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &RedactedHeaders(&self.headers))
            .field("body", &self.body)
            .field("timeout_ms", &self.timeout_ms)
            .field("follow_redirects", &self.follow_redirects)
            .finish()
    }
}

/// Transport-level response; header names are lowercase.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, v)| *k == name && !v.trim().is_empty())
            .map(|(_, v)| v.as_str())
    }

    fn first_header(&self, keys: &[&str]) -> Option<String> {
        keys.iter()
            .find_map(|k| self.header(k))
            .map(|v| v.trim().to_string())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// JSON body; an empty body is `null`.
    pub fn json_value(&self) -> Result<Value, ApiError> {
        if self.body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&self.body).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        serde_json::from_value(self.json_value()?).map_err(|e| ApiError::Decode(e.to_string()))
    }
}

/// Response metadata (`server-version-update` / `server-plugin-support-update` sources).
pub fn extract_server_meta(response: &HttpResponse) -> ServerMeta {
    let version = response
        .first_header(CPA_VERSION_HEADER_KEYS)
        .or_else(|| response.first_header(VERSION_HEADER_KEYS));
    let build_date = response
        .first_header(CPA_BUILD_DATE_HEADER_KEYS)
        .or_else(|| response.first_header(BUILD_DATE_HEADER_KEYS));
    let supports_plugin = response
        .first_header(CPA_SUPPORT_PLUGIN_HEADER_KEYS)
        .and_then(|v| parse_bool_header(&v));
    ServerMeta {
        version,
        build_date,
        supports_plugin,
    }
}

fn parse_bool_header(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Client                                                                                       */
/* ------------------------------------------------------------------------------------------ */

/// Events the React client dispatched on `window`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    /// A current-connection request returned 401: log out.
    Unauthorized,
    ServerVersionUpdate {
        version: Option<String>,
        build_date: Option<String>,
    },
    PluginSupportUpdate {
        supports_plugin: bool,
    },
}

#[derive(Debug, Default)]
struct Shared {
    revision: AtomicU64,
    meta: Mutex<ServerMeta>,
    events: Mutex<Vec<ClientEvent>>,
}

/// Captured connection revision for read-modify-write sequences (`guardConfigConnection`).
#[derive(Debug, Clone)]
pub struct ConnectionGuard {
    shared: Arc<Shared>,
    revision: u64,
}

impl ConnectionGuard {
    pub fn is_current(&self) -> bool {
        self.shared.revision.load(Ordering::SeqCst) == self.revision
    }

    /// Call before each dependent write.
    pub fn check(&self) -> Result<(), ApiError> {
        if self.is_current() {
            Ok(())
        } else {
            Err(ApiError::StaleConnection)
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// Management API client. Cheap to clone; clones share revision, metadata and the event queue.
#[derive(Clone)]
pub struct ApiClient {
    api_base: String,
    management_key: String,
    timeout_ms: u64,
    /// Revision this client's credentials belong to.
    revision: u64,
    shared: Arc<Shared>,
    #[cfg(not(target_arch = "wasm32"))]
    http: reqwest::Client,
}

impl std::fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the management key.
        f.debug_struct("ApiClient")
            .field("api_base", &self.api_base)
            .field("has_management_key", &!self.management_key.is_empty())
            .field("revision", &self.revision)
            .finish()
    }
}

impl Default for ApiClient {
    fn default() -> Self {
        Self::new("", "")
    }
}

impl ApiClient {
    pub fn new(api_base: &str, management_key: &str) -> Self {
        Self {
            api_base: normalize_api_base(api_base),
            management_key: management_key.to_string(),
            timeout_ms: REQUEST_TIMEOUT_MS,
            revision: 0,
            shared: Arc::new(Shared::default()),
            #[cfg(not(target_arch = "wasm32"))]
            http: native_client(true),
        }
    }

    /// `setConfig`: a different base or key starts a new connection revision, invalidating every
    /// other clone and every pending response of the old connection.
    pub fn set_config(&mut self, api_base: &str, management_key: &str, timeout_ms: Option<u64>) {
        let base = normalize_api_base(api_base);
        if base != self.api_base || management_key != self.management_key {
            self.revision = self.shared.revision.fetch_add(1, Ordering::SeqCst) + 1;
            if let Ok(mut meta) = self.shared.meta.lock() {
                *meta = ServerMeta::default();
            }
            if let Ok(mut events) = self.shared.events.lock() {
                events.clear();
            }
        }
        self.api_base = base;
        self.management_key = management_key.to_string();
        self.timeout_ms = timeout_ms.unwrap_or(REQUEST_TIMEOUT_MS);
    }

    /// Logout / connection teardown: invalidates in-flight work without a new connection.
    pub fn clear(&mut self) {
        self.set_config("", "", None);
    }

    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    /// `computeApiUrl`: the management API root for display.
    pub fn management_url(&self) -> String {
        if self.api_base.is_empty() {
            String::new()
        } else {
            format!("{}{MANAGEMENT_API_PREFIX}", self.api_base)
        }
    }

    pub fn has_management_key(&self) -> bool {
        !self.management_key.is_empty()
    }

    pub fn connection_revision(&self) -> u64 {
        self.shared.revision.load(Ordering::SeqCst)
    }

    pub fn is_current(&self) -> bool {
        self.connection_revision() == self.revision
    }

    pub fn guard(&self) -> ConnectionGuard {
        ConnectionGuard {
            shared: self.shared.clone(),
            revision: self.revision,
        }
    }

    /// Latest version/build/plugin metadata seen on a current-connection response.
    pub fn server_meta(&self) -> ServerMeta {
        self.shared
            .meta
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default()
    }

    /// Plugin routes are only shown when the backend advertised support.
    pub fn supports_plugins(&self) -> bool {
        self.server_meta().supports_plugin == Some(true)
    }

    pub fn drain_events(&self) -> Vec<ClientEvent> {
        self.shared
            .events
            .lock()
            .map(|mut e| std::mem::take(&mut *e))
            .unwrap_or_default()
    }

    pub fn url_for(&self, target: &Target) -> String {
        resolve_url(&self.api_base, target)
    }

    fn emit(&self, event: ClientEvent) {
        if let Ok(mut events) = self.shared.events.lock() {
            events.push(event);
        }
    }

    fn record_meta(&self, response: &HttpResponse) {
        let meta = extract_server_meta(response);
        if meta.version.is_some() || meta.build_date.is_some() {
            // A response carrying only one of the headers must not erase the other.
            if let Ok(mut current) = self.shared.meta.lock() {
                if meta.version.is_some() {
                    current.version = meta.version.clone();
                }
                if meta.build_date.is_some() {
                    current.build_date = meta.build_date.clone();
                }
            }
            self.emit(ClientEvent::ServerVersionUpdate {
                version: meta.version,
                build_date: meta.build_date,
            });
        }
        if let Some(supports_plugin) = meta.supports_plugin {
            if let Ok(mut current) = self.shared.meta.lock() {
                current.supports_plugin = Some(supports_plugin);
            }
            self.emit(ClientEvent::PluginSupportUpdate { supports_plugin });
        }
    }

    fn build(&self, request: ApiRequest) -> Result<HttpRequest, ApiError> {
        if self.api_base.is_empty() && !matches!(request.target, Target::Absolute(_)) {
            return Err(ApiError::NotConfigured);
        }
        let mut url = self.url_for(&request.target);
        if !request.query.is_empty() {
            let params: Vec<(&str, Option<String>)> = request
                .query
                .iter()
                .map(|(k, v)| (k.as_str(), Some(v.clone())))
                .collect();
            let q = build_query(&params);
            if url.contains('?') {
                url.push('&');
                url.push_str(&q[1..]);
            } else {
                url.push_str(&q);
            }
        }
        let management = request.is_management();
        let mut headers = request.headers;
        let has_auth = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        // The management key only ever goes to `/v8/management` on the configured base: never to
        // `Target::Root` (public `/v1/models`, plugin paths) or `Target::Absolute` (other origins).
        if management && !has_auth && !self.management_key.is_empty() {
            headers.push((
                "Authorization".into(),
                format!("Bearer {}", self.management_key),
            ));
        }
        Ok(HttpRequest {
            method: request.method,
            url,
            headers,
            body: request.body,
            timeout_ms: request.timeout_ms.unwrap_or(self.timeout_ms),
            follow_redirects: true,
        })
    }

    /// Send a request and return the raw 2xx response. Non-2xx responses become
    /// [`ApiError::Http`]; a 401 from a current-connection management request queues
    /// [`ClientEvent::Unauthorized`].
    pub async fn send(&self, request: ApiRequest) -> Result<HttpResponse, ApiError> {
        if !self.is_current() {
            return Err(ApiError::StaleConnection);
        }
        // Captured before `build` consumes the request.
        let management = request.is_management();
        let http = self.build(request)?;
        let response = self.transport(http).await;
        // Stale responses never touch state, including the unauthorized signal.
        if !self.is_current() {
            return Err(ApiError::StaleConnection);
        }
        self.finish(management, response?)
    }

    /// Turn a current-connection response into the result of [`ApiClient::send`]. Only
    /// management responses record server metadata or signal a logout: a 401 from `/v1/models`
    /// with a client key, or from a plugin resource, says nothing about the management session.
    fn finish(&self, management: bool, response: HttpResponse) -> Result<HttpResponse, ApiError> {
        if response.is_success() {
            if management {
                self.record_meta(&response);
            }
            return Ok(response);
        }
        if management && response.status == 401 {
            self.emit(ClientEvent::Unauthorized);
        }
        let fallback = format!("Request failed with status code {}", response.status);
        let (message, api_code) = parse_api_error_response(&response.body, &fallback);
        Err(ApiError::Http {
            status: response.status,
            message,
            api_code,
            body: response.body,
        })
    }

    pub async fn send_json(&self, request: ApiRequest) -> Result<Value, ApiError> {
        self.send(request).await?.json_value()
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, ApiError> {
        self.send_json(ApiRequest::get(path)).await
    }

    pub async fn get_text(&self, path: &str) -> Result<String, ApiError> {
        Ok(self.send(ApiRequest::get(path)).await?.body)
    }

    pub async fn post_json(&self, path: &str, body: &impl Serialize) -> Result<Value, ApiError> {
        self.send_json(ApiRequest::post(path).json(body)?).await
    }

    pub async fn post_empty(&self, path: &str) -> Result<Value, ApiError> {
        self.send_json(ApiRequest::post(path)).await
    }

    pub async fn put_json(&self, path: &str, body: &impl Serialize) -> Result<Value, ApiError> {
        self.send_json(ApiRequest::put(path).json(body)?).await
    }

    pub async fn patch_json(&self, path: &str, body: &impl Serialize) -> Result<Value, ApiError> {
        self.send_json(ApiRequest::patch(path).json(body)?).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value, ApiError> {
        self.send_json(ApiRequest::delete(path)).await
    }

    /// Verify a v8 login. Only a 404 here triggers the legacy probe, and only to replace the
    /// error with [`ApiError::LegacyBackend`]; it never supplies data or logs in.
    pub async fn verify_login(&self) -> Result<ServerMeta, ApiError> {
        match self.send(ApiRequest::get("/config")).await {
            Ok(_) => Ok(self.server_meta()),
            Err(error) if error.status() == Some(404) => {
                let current = self.is_current();
                if current && probe_legacy_backend(&self.api_base, &self.management_key).await {
                    Err(ApiError::LegacyBackend)
                } else {
                    Err(error)
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn transport(&self, request: HttpRequest) -> Result<HttpResponse, ApiError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            native_send(&self.http, request).await
        }
        #[cfg(target_arch = "wasm32")]
        {
            wasm_send(request).await
        }
    }
}

/// Diagnostic probe (`legacyBackendProbe.ts`): does `GET /v0/management/config` return a JSON
/// object for this key? Use it only after a v8 login 404. Errors, 401/403 and redirects all
/// return `false`; the response never reaches application state or the client's event queue.
pub async fn probe_legacy_backend(api_base: &str, management_key: &str) -> bool {
    let base = normalize_api_base(api_base);
    if base.is_empty() || management_key.is_empty() {
        return false;
    }
    let request = HttpRequest {
        method: Method::Get,
        url: format!("{base}/v0/management/config"),
        headers: vec![("Authorization".into(), format!("Bearer {management_key}"))],
        body: None,
        timeout_ms: LEGACY_PROBE_TIMEOUT_MS,
        follow_redirects: false,
    };
    #[cfg(not(target_arch = "wasm32"))]
    let response = native_send(&native_client(false), request).await;
    #[cfg(target_arch = "wasm32")]
    let response = wasm_send(request).await;
    match response {
        Ok(r) if r.is_success() => is_legacy_config_body(&r.body),
        _ => false,
    }
}

/// A v0 config response is a JSON object.
pub fn is_legacy_config_body(body: &str) -> bool {
    matches!(serde_json::from_str::<Value>(body), Ok(Value::Object(_)))
}

/// Current time in unix milliseconds on both targets.
pub fn now_ms() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Native transport                                                                             */
/* ------------------------------------------------------------------------------------------ */

#[cfg(not(target_arch = "wasm32"))]
fn native_client(follow_redirects: bool) -> reqwest::Client {
    let policy = if follow_redirects {
        reqwest::redirect::Policy::default()
    } else {
        reqwest::redirect::Policy::none()
    };
    reqwest::Client::builder()
        .redirect(policy)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

#[cfg(not(target_arch = "wasm32"))]
async fn native_send(
    client: &reqwest::Client,
    request: HttpRequest,
) -> Result<HttpResponse, ApiError> {
    let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
        .map_err(|e| ApiError::InvalidInput(e.to_string()))?;
    let mut builder = client
        .request(method, &request.url)
        .timeout(std::time::Duration::from_millis(request.timeout_ms));
    for (key, value) in &request.headers {
        builder = builder.header(key.as_str(), value.as_str());
    }
    if let Some(body) = request.body {
        builder = builder
            .header("Content-Type", body.content_type)
            .body(body.content);
    }
    let response = builder
        .send()
        .await
        .map_err(|e| ApiError::Network(e.to_string()))?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_ascii_lowercase(), v.to_string()))
        })
        .collect();
    let body = response
        .text()
        .await
        .map_err(|e| ApiError::Network(e.to_string()))?;
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

/* ------------------------------------------------------------------------------------------ */
/* Browser transport                                                                            */
/* ------------------------------------------------------------------------------------------ */

#[cfg(target_arch = "wasm32")]
fn js_error(value: wasm_bindgen::JsValue) -> ApiError {
    let text = value
        .as_string()
        .or_else(|| {
            js_sys::Reflect::get(&value, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| "fetch failed".to_string());
    ApiError::Network(text)
}

/// Owns the abort timer of one fetch. Dropping it (on success, on any early `?` return, or when
/// the future itself is dropped) clears the pending timeout and frees the closure, so no
/// per-request closure is leaked into the wasm heap.
#[cfg(target_arch = "wasm32")]
struct AbortTimerGuard {
    window: web_sys::Window,
    handle: i32,
    _callback: wasm_bindgen::closure::Closure<dyn FnMut()>,
}

#[cfg(target_arch = "wasm32")]
impl Drop for AbortTimerGuard {
    fn drop(&mut self) {
        self.window.clear_timeout_with_handle(self.handle);
        // `_callback` is dropped right after this, releasing the JS function.
    }
}

#[cfg(target_arch = "wasm32")]
fn install_abort_timeout(
    window: &web_sys::Window,
    init: &web_sys::RequestInit,
    timeout_ms: u64,
) -> Option<AbortTimerGuard> {
    use wasm_bindgen::{JsCast, closure::Closure};

    let ctor = js_sys::Reflect::get(&js_sys::global(), &"AbortController".into()).ok()?;
    let ctor = ctor.dyn_ref::<js_sys::Function>()?;
    let controller = js_sys::Reflect::construct(ctor, &js_sys::Array::new()).ok()?;
    let signal = js_sys::Reflect::get(&controller, &"signal".into()).ok()?;
    js_sys::Reflect::set(init, &"signal".into(), &signal).ok()?;
    let callback = Closure::<dyn FnMut()>::new(move || {
        let abort_fn = js_sys::Reflect::get(&controller, &"abort".into()).ok();
        if let Some(f) = abort_fn
            .as_ref()
            .and_then(|f| f.dyn_ref::<js_sys::Function>())
        {
            let _ = f.call0(&controller);
        }
    });
    let handle = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            timeout_ms.min(i32::MAX as u64) as i32,
        )
        .ok()?;
    Some(AbortTimerGuard {
        window: window.clone(),
        handle,
        _callback: callback,
    })
}

#[cfg(target_arch = "wasm32")]
async fn wasm_send(request: HttpRequest) -> Result<HttpResponse, ApiError> {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or_else(|| ApiError::Network("no window".into()))?;
    let init = web_sys::RequestInit::new();
    init.set_method(request.method.as_str());
    init.set_mode(web_sys::RequestMode::Cors);
    if let Some(body) = &request.body {
        init.set_body(&JsValue::from_str(&body.content));
    }
    if !request.follow_redirects {
        // `RequestRedirect` is not a bound feature; the init object is a plain JS object.
        let _ = js_sys::Reflect::set(&init, &"redirect".into(), &"manual".into());
    }

    // Timeout through an AbortController looked up dynamically (no extra web-sys features).
    // The guard lives until this function returns on any path and then clears the timer.
    let _timer = install_abort_timeout(&window, &init, request.timeout_ms);

    let req = web_sys::Request::new_with_str_and_init(&request.url, &init).map_err(js_error)?;
    let headers = req.headers();
    for (key, value) in &request.headers {
        headers.set(key, value).map_err(js_error)?;
    }
    if let Some(body) = &request.body {
        headers
            .set("Content-Type", &body.content_type)
            .map_err(js_error)?;
    }

    async {
        let value = JsFuture::from(window.fetch_with_request(&req))
            .await
            .map_err(js_error)?;
        let response: web_sys::Response = value.dyn_into().map_err(js_error)?;
        let status = response.status();
        let response_headers = response.headers();
        let mut headers = Vec::new();
        for key in TRACKED_RESPONSE_HEADERS {
            if let Ok(Some(value)) = response_headers.get(key) {
                headers.push(((*key).to_string(), value));
            }
        }
        let text = JsFuture::from(response.text().map_err(js_error)?)
            .await
            .map_err(js_error)?
            .as_string()
            .unwrap_or_default();
        Ok(HttpResponse {
            status,
            headers,
            body: text,
        })
    }
    .await
}

/* ------------------------------------------------------------------------------------------ */
/* Tests                                                                                        */
/* ------------------------------------------------------------------------------------------ */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_api_base() {
        assert_eq!(
            normalize_api_base(" localhost:8317/ "),
            "http://localhost:8317"
        );
        assert_eq!(
            normalize_api_base("https://h.example/v8/management/"),
            "https://h.example"
        );
        assert_eq!(normalize_api_base("HTTP://x"), "HTTP://x");
        assert_eq!(normalize_api_base(""), "");
    }

    #[test]
    fn resolves_management_root_and_plugin_paths() {
        let base = "http://h:1";
        assert_eq!(
            resolve_url(base, &Target::Management("/config".into())),
            "http://h:1/v8/management/config"
        );
        assert_eq!(
            resolve_url(base, &Target::Management("/v8/management/config".into())),
            "http://h:1/v8/management/config"
        );
        assert_eq!(
            resolve_url(base, &Target::Root("/v1/models".into())),
            "http://h:1/v1/models"
        );
        assert_eq!(
            resolve_url(base, &Target::Root("/plugins/acme/ui".into())),
            "http://h:1/plugins/acme/ui"
        );
    }

    #[test]
    fn parses_error_envelopes() {
        assert_eq!(
            parse_api_error_response(r#"{"error":"not_found","message":"missing"}"#, "x"),
            ("missing".into(), Some("not_found".into()))
        );
        assert_eq!(
            parse_api_error_response(r#"{"error":"bad thing"}"#, "x"),
            ("bad thing".into(), Some("bad thing".into()))
        );
        assert_eq!(
            parse_api_error_response(r#"{"error":{"code":"c","message":"m"}}"#, "x"),
            ("m".into(), Some("c".into()))
        );
        assert_eq!(
            parse_api_error_response("", "fallback"),
            ("fallback".into(), None)
        );
        assert_eq!(
            parse_api_error_response("plain", "f"),
            ("plain".into(), None)
        );
    }

    #[test]
    fn extracts_server_meta_with_cpa_priority() {
        let response = HttpResponse {
            status: 200,
            headers: vec![
                ("x-server-version".into(), "old".into()),
                ("x-cpa-version".into(), "8.1.0".into()),
                ("x-server-build-date".into(), "2026-11-01".into()),
                ("x-cpa-support-plugin".into(), "yes".into()),
            ],
            body: String::new(),
        };
        let meta = extract_server_meta(&response);
        assert_eq!(meta.version.as_deref(), Some("8.1.0"));
        assert_eq!(meta.build_date.as_deref(), Some("2026-11-01"));
        assert_eq!(meta.supports_plugin, Some(true));
    }

    #[test]
    fn set_config_invalidates_clones() {
        let mut client = ApiClient::new("h:1", "k");
        let pinned = client.clone();
        let guard = client.guard();
        assert!(pinned.is_current() && guard.is_current());
        client.set_config("h:1", "k", None);
        assert!(pinned.is_current(), "same connection keeps the revision");
        client.set_config("h:2", "k", None);
        assert!(!pinned.is_current());
        assert!(guard.check().is_err());
        assert!(client.is_current());
        let err = crate::api::block_on(pinned.send(ApiRequest::get("/config"))).unwrap_err();
        assert!(err.is_stale());
    }

    #[test]
    fn builds_bearer_and_query() {
        let client = ApiClient::new("h:1", "secret");
        let req = client
            .build(
                ApiRequest::get("/observability/logs")
                    .query("after", 5)
                    .query("cursor", "a b"),
            )
            .unwrap();
        assert_eq!(
            req.url,
            "http://h:1/v8/management/observability/logs?after=5&cursor=a%20b"
        );
        assert!(
            req.headers
                .contains(&("Authorization".into(), "Bearer secret".into()))
        );
        let public = client
            .build(
                ApiRequest::new(Method::Get, Target::Root("/v1/models".into()))
                    .without_management_auth(),
            )
            .unwrap();
        assert!(public.headers.is_empty());
        assert!(!format!("{client:?}").contains("secret"));
    }

    #[test]
    fn legacy_body_must_be_an_object() {
        assert!(is_legacy_config_body(r#"{"debug":false}"#));
        assert!(!is_legacy_config_body("[]"));
        assert!(!is_legacy_config_body("<html>"));
    }

    #[test]
    fn management_key_never_leaves_management_targets() {
        let client = ApiClient::new("h:1", "secret");
        let has_bearer = |req: &HttpRequest| {
            req.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization") || v.contains("secret"))
        };
        // management_auth defaults to true, but the target decides.
        let absolute = client
            .build(ApiRequest::new(
                Method::Get,
                Target::Absolute("https://evil.example/x".into()),
            ))
            .unwrap();
        assert!(!has_bearer(&absolute));
        let root = client
            .build(ApiRequest::new(
                Method::Get,
                Target::Root("/plugins/q/ui".into()),
            ))
            .unwrap();
        assert!(!has_bearer(&root));
        let mgmt = client.build(ApiRequest::get("/config")).unwrap();
        assert!(has_bearer(&mgmt));
        let opted_out = client
            .build(ApiRequest::get("/config").without_management_auth())
            .unwrap();
        assert!(!has_bearer(&opted_out));
        // A caller-supplied Authorization is kept as-is (e.g. a client key for /v1/models).
        let client_key = client
            .build(
                ApiRequest::new(Method::Get, Target::Root("/v1/models".into()))
                    .header("Authorization", "Bearer client"),
            )
            .unwrap();
        assert_eq!(
            client_key.headers,
            vec![("Authorization".to_string(), "Bearer client".to_string())]
        );
    }

    #[test]
    fn root_target_cannot_escape_api_base() {
        let base = "http://h:1";
        for path in [
            "//evil.example/x",
            "///evil.example/x",
            "/\\evil.example/x",
            "\\\\evil.example/x",
            " //evil.example/x",
        ] {
            let url = resolve_url(base, &Target::Root(path.into()));
            assert_eq!(url, "http://h:1/evil.example/x", "{path:?}");
        }
        assert_eq!(
            resolve_url(base, &Target::Root("plugins/q".into())),
            "http://h:1/plugins/q"
        );
        assert_eq!(resolve_url(base, &Target::Root("/".into())), "http://h:1");
        assert_eq!(
            resolve_url(base, &Target::Management("//evil.example".into())),
            "http://h:1/v8/management/evil.example"
        );
    }

    fn response(status: u16, headers: &[(&str, &str)]) -> HttpResponse {
        HttpResponse {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: String::new(),
        }
    }

    #[test]
    fn only_management_401_signals_logout_and_only_management_records_meta() {
        let client = ApiClient::new("h:1", "k");
        assert!(ApiRequest::get("/config").is_management());
        assert!(!ApiRequest::new(Method::Get, Target::Root("/v1/models".into())).is_management());
        assert!(
            !ApiRequest::new(Method::Get, Target::Absolute("https://x".into())).is_management()
        );
        assert!(
            !ApiRequest::get("/config")
                .without_management_auth()
                .is_management()
        );

        // A public or plugin 401 is an error but never a logout.
        let err = client.finish(false, response(401, &[])).unwrap_err();
        assert!(err.is_unauthorized());
        assert!(client.drain_events().is_empty());
        // Non-management success never records metadata (plugin support stays unknown).
        client
            .finish(
                false,
                response(
                    200,
                    &[("x-cpa-version", "9.9.9"), ("x-cpa-support-plugin", "true")],
                ),
            )
            .unwrap();
        assert_eq!(client.server_meta(), ServerMeta::default());
        assert!(client.drain_events().is_empty());

        // Management 401 does log out.
        let err = client.finish(true, response(401, &[])).unwrap_err();
        assert!(err.is_unauthorized());
        assert_eq!(client.drain_events(), vec![ClientEvent::Unauthorized]);
    }

    #[test]
    fn record_meta_keeps_fields_missing_from_a_response() {
        let client = ApiClient::new("h:1", "k");
        client
            .finish(
                true,
                response(
                    200,
                    &[
                        ("x-cpa-version", "8.1.0"),
                        ("x-cpa-build-date", "2026-11-01"),
                    ],
                ),
            )
            .unwrap();
        client
            .finish(true, response(200, &[("x-cpa-version", "8.2.0")]))
            .unwrap();
        let meta = client.server_meta();
        assert_eq!(meta.version.as_deref(), Some("8.2.0"));
        assert_eq!(meta.build_date.as_deref(), Some("2026-11-01"));
        client
            .finish(true, response(200, &[("x-cpa-build-date", "2026-11-20")]))
            .unwrap();
        let meta = client.server_meta();
        assert_eq!(meta.version.as_deref(), Some("8.2.0"));
        assert_eq!(meta.build_date.as_deref(), Some("2026-11-20"));
    }

    #[test]
    fn request_debug_output_redacts_credentials() {
        let client = ApiClient::new("h:1", "mgmt-secret");
        let http = client
            .build(
                ApiRequest::get("/config")
                    .header("x-api-key", "xak-secret")
                    .header("X-Goog-Api-Key", "goog-secret")
                    .header("x-management-key", "mk-secret")
                    .header("Accept", "application/json"),
            )
            .unwrap();
        let debug = format!("{http:?}");
        for secret in ["mgmt-secret", "xak-secret", "goog-secret", "mk-secret"] {
            assert!(!debug.contains(secret), "{secret} leaked: {debug}");
        }
        assert!(debug.contains("application/json"));
        assert!(debug.contains("<redacted>"));
        let api = ApiRequest::get("/x").header("Authorization", "Bearer abc-secret");
        assert!(!format!("{api:?}").contains("abc-secret"));
    }
}
