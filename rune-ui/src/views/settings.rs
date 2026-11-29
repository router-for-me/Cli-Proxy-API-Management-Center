//! Settings: one workspace for Providers (with the Quick-Add hub: OAuth, API key or auth file),
//! Proxy keys, Proxy config (structured or raw YAML), the Models catalog, Plugins (only when the
//! backend supports them) and Export / Import of a workspace bundle.
//!
//! Every request goes through `crate::api` with the session's shared `ApiClient`. Each task
//! captures `s.session.revision` before it starts and its answer is dropped when the session
//! moved on (logout, reconnect), so an old server never writes into a new session's state.

use std::collections::BTreeMap;
use std::future::Future;

use rune::{Current, El, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Field, SegmentedControl, Switch, TextArea, TextInput};
use serde_json::{Map, Value, json};

use crate::api::bundle::{self, ChangeKind, WorkspaceImportDiff, WorkspaceSnapshot};
use crate::api::http::{ApiClient, ApiError, now_ms};
use crate::api::providers::{self, PROVIDER_BRAND_ORDER, PROVIDER_DESCRIPTORS};
use crate::api::types::{
    AuthFileItem, OAuthStatus, PluginEntry, ProviderBrand, ProviderDescriptor, ProviderEntry,
    ProviderKeyEntry,
};
use crate::api::{config, plugins, quotas};
use crate::state::{
    AppState, AuthMethod, BRANDS, ModelEntry, PluginInfo, ProviderSummary, Route, SettingsTab,
    spawn_task,
};
use crate::theme::{Theme, Tone, icons, metrics, ty};
use crate::views::{badge, card, empty_state, page};

// ---------------------------------------------------------------------------------------------
// Async plumbing
// ---------------------------------------------------------------------------------------------

/// `Send` natively (tokio worker threads), nothing on the web (single-threaded `spawn_local`).
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> MaybeSend for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T> MaybeSend for T {}

/// Runs `make(client)` off the UI thread and lands its output with `apply` on the UI thread,
/// unless the session revision changed meanwhile. Returns false when there is no app handle
/// (headless tests), in which case nothing runs.
fn spawn_api<T, Fut, M, A>(s: &AppState, make: M, apply: A) -> bool
where
    M: FnOnce(ApiClient) -> Fut,
    Fut: Future<Output = T> + MaybeSend + 'static,
    T: Send + 'static,
    A: FnOnce(&mut AppState, &mut Tx, T) -> bool + Send + 'static,
{
    let Some(handle) = s.handle.clone() else {
        return false;
    };
    let revision = s.session.revision;
    let fut = make(s.session.client.clone());
    spawn_task(async move {
        let out = fut.await;
        handle.update_if(move |s, tx| {
            if !s.session.is_current(revision) {
                return false;
            }
            apply(s, tx, out)
        });
    });
    true
}

/// [`spawn_api`] for a tab load: the answer is also dropped when another tab load started since
/// (`s.settings.request_id` moved on), so a slow answer for a tab the user left can never
/// overwrite the state or the `loading` flag the newer load owns.
fn spawn_tab_api<T, Fut, M, A>(s: &AppState, make: M, apply: A) -> bool
where
    M: FnOnce(ApiClient) -> Fut,
    Fut: Future<Output = T> + MaybeSend + 'static,
    T: Send + 'static,
    A: FnOnce(&mut AppState, &mut Tx, T) -> bool + Send + 'static,
{
    let request_id = s.settings.request_id;
    spawn_api(s, make, move |s, tx, out| {
        if s.settings.request_id != request_id {
            return false;
        }
        apply(s, tx, out)
    })
}

/// Generation of the Quick-Add OAuth flow. Bumped whenever a flow starts or the brand / method
/// changes, so an authorization-URL answer for an abandoned flow is dropped (and cancelled).
static OAUTH_FLOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn bump_oauth_flow() -> u64 {
    OAUTH_FLOW.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

fn oauth_flow() -> u64 {
    OAUTH_FLOW.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep_ms(ms: u64) {
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

#[cfg(target_arch = "wasm32")]
async fn sleep_ms(ms: u64) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            let _ = window
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms.min(i32::MAX as u64) as i32);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Error text for the UI; `None` for stale-connection errors, which are dropped silently.
fn err_text(e: &ApiError) -> Option<String> {
    (!e.is_stale()).then(|| e.to_string())
}

const OAUTH_POLL_MS: u64 = 2_000;

// ---------------------------------------------------------------------------------------------
// Brands
// ---------------------------------------------------------------------------------------------

/// A Quick-Add brand: the curated `BRANDS` first, then every other descriptor brand (API key only).
#[derive(Clone, Copy)]
struct BrandOpt {
    id: &'static str,
    name: &'static str,
    methods: &'static [AuthMethod],
}

const API_KEY_ONLY: &[AuthMethod] = &[AuthMethod::ApiKey];

fn extra_brand_name(b: ProviderBrand) -> &'static str {
    match b {
        ProviderBrand::Gemini => "Gemini",
        ProviderBrand::Interactions => "Gemini Interactions",
        ProviderBrand::Codex => "Codex / OpenAI",
        ProviderBrand::Meta => "Meta",
        ProviderBrand::Xai => "xAI",
        ProviderBrand::Claude => "Claude",
        ProviderBrand::Vertex => "Vertex AI",
        ProviderBrand::OpenaiCompatibility => "OpenAI-compatible",
        ProviderBrand::ApikeyFun => "APIKey.fun",
        ProviderBrand::FennoAi => "Fenno AI",
        ProviderBrand::QiniuCloud => "Qiniu Cloud",
        ProviderBrand::AiCodeMirror => "AICodeMirror",
        ProviderBrand::Kimi => "Kimi",
    }
}

fn all_brands() -> Vec<BrandOpt> {
    let mut out: Vec<BrandOpt> =
        BRANDS.iter().map(|b| BrandOpt { id: b.id, name: b.name, methods: b.methods }).collect();
    for b in PROVIDER_BRAND_ORDER {
        if !out.iter().any(|o| o.id == b.id()) {
            out.push(BrandOpt { id: b.id(), name: extra_brand_name(b), methods: API_KEY_ONLY });
        }
    }
    out
}

fn find_brand(id: &str) -> Option<BrandOpt> {
    all_brands().into_iter().find(|b| b.id == id)
}

fn brand_name(id: &str) -> String {
    find_brand(id).map(|b| b.name.to_owned()).unwrap_or_else(|| id.to_owned())
}

/// The UI capability descriptor for a brand id, when it has API-key settings.
fn descriptor_for(id: &str) -> Option<&'static ProviderDescriptor> {
    PROVIDER_DESCRIPTORS.iter().find(|d| d.id.id() == id)
}

/// The v8 `api-keys` family an API key for this brand is stored in.
fn family_for(id: &str) -> Option<&'static str> {
    let d = descriptor_for(id)?;
    Some(d.id.config_family().unwrap_or("openai-compatibility"))
}

/// Preset endpoints (label, OpenAI-compatible base URL) for sponsor brands, which are stored in
/// `openai-compatibility` and recognised by base URL. The first entry is the default, so a save
/// or test never sends an empty base URL. Mirrors `src/features/providers/{kimi,sponsor,fennoAI,
/// qiniuCloud,aiCodeMirror}.ts`.
fn sponsor_presets(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "kimi" => &[("Global", "https://api.moonshot.ai/v1"), ("China", "https://api.moonshot.cn/v1")],
        "apikeyFun" => &[("Standard", "https://api.apikey.fan/v1"), ("Direct", "https://slb.apikey.fan/v1")],
        "fennoAI" => &[("Default", "https://api.fenno.ai/v1")],
        "qiniuCloud" => &[("China", "https://api.qnaigc.com/v1"), ("Global", "https://api.modelink.ai/v1")],
        "aiCodeMirror" => &[("Global", "https://api.aicodemirror.ai/v1"), ("China", "https://api.claudecode.net.cn/v1")],
        _ => &[],
    }
}

/// The endpoint a native family uses when its base URL is left empty (what the backend fills
/// in), so Test Connection probes the real default instead of an empty URL.
fn default_base_url(family: &str) -> Option<&'static str> {
    match family {
        "codex" => Some("https://api.openai.com/v1"),
        "meta" => Some("https://api.meta.ai/v1"),
        "xai" => Some("https://api.x.ai/v1"),
        "claude" => Some("https://api.anthropic.com"),
        "gemini" | "interactions" => Some("https://generativelanguage.googleapis.com"),
        _ => None,
    }
}

fn selected_brand(s: &AppState) -> Option<BrandOpt> {
    s.settings.quick_add.brand.and_then(find_brand)
}

fn trimmed(edit: &rune::TextEdit) -> String {
    edit.text.trim().to_owned()
}

fn non_empty(v: String) -> Option<String> {
    (!v.is_empty()).then_some(v)
}

// ---------------------------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------------------------

/// Tabs this session may show (Plugins is gated on backend support).
pub fn visible_tabs(s: &AppState) -> Vec<SettingsTab> {
    SettingsTab::ALL
        .into_iter()
        .filter(|t| *t != SettingsTab::Plugins || s.session.plugins_supported)
        .collect()
}

/// Loads whatever the current Settings tab shows. Safe to call on every visit.
pub fn load_settings_tab(s: &mut AppState) {
    if !s.session.connected() {
        return;
    }
    // A tab hidden by backend support (Plugins) falls back to Providers.
    if !visible_tabs(s).contains(&s.settings.tab) {
        if s.route.is_settings() {
            s.navigate(Route::Settings(SettingsTab::Providers));
        } else {
            s.settings.tab = SettingsTab::Providers;
        }
    }
    // A new tab load supersedes any in flight: their answers are dropped and this load owns
    // `loading` (Backup loads nothing, so `loading` must not stay stuck from an older tab).
    s.settings.request_id = s.settings.request_id.wrapping_add(1);
    s.settings.loading = false;
    s.settings.confirm_delete = None;
    match s.settings.tab {
        SettingsTab::Providers => load_providers(s),
        SettingsTab::ProxyKeys => load_proxy_keys(s),
        SettingsTab::ProxyConfig => load_config(s),
        SettingsTab::ModelsCatalog => load_models(s),
        SettingsTab::Plugins => {
            if s.session.plugins_supported {
                load_plugins(s);
            }
        }
        SettingsTab::Backup => {}
    }
}

fn open_tab(s: &mut AppState, tab: SettingsTab) {
    s.open_settings(tab);
    s.settings.error = None;
    load_settings_tab(s);
}

/// What a provider row points at, encoded in `ProviderSummary::id`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProviderRef {
    /// `api-keys.<family>[index]`, guarded by its name.
    Group { family: String, index: usize, name: String },
    /// A credential (auth file) by file name.
    File { name: String },
}

impl ProviderRef {
    fn encode(&self) -> String {
        match self {
            ProviderRef::Group { family, index, name } => format!("key:{family}:{index}:{name}"),
            ProviderRef::File { name } => format!("file:{name}"),
        }
    }

    fn parse(id: &str) -> Option<ProviderRef> {
        if let Some(name) = id.strip_prefix("file:") {
            return Some(ProviderRef::File { name: name.to_owned() });
        }
        let rest = id.strip_prefix("key:")?;
        let mut parts = rest.splitn(3, ':');
        let family = parts.next()?.to_owned();
        let index = parts.next()?.parse().ok()?;
        let name = parts.next().unwrap_or("").to_owned();
        Some(ProviderRef::Group { family, index, name })
    }
}

fn group_summary(p: &ProviderEntry) -> ProviderSummary {
    let brand = ProviderBrand::from_family(&p.family).map(|b| b.id().to_owned()).unwrap_or_else(|| p.family.clone());
    let keys = p.keys.len();
    let endpoint = p.base_url.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| "default endpoint".into());
    let status = if p.disabled {
        Tone::Neutral
    } else if keys == 0 {
        Tone::Warn
    } else {
        Tone::Ok
    };
    ProviderSummary {
        id: ProviderRef::Group { family: p.family.clone(), index: p.group_index, name: p.name.clone() }.encode(),
        brand,
        label: if p.name.is_empty() { format!("{} #{}", p.family, p.group_index + 1) } else { p.name.clone() },
        method: AuthMethod::ApiKey,
        disabled: p.disabled,
        status,
        detail: format!("{endpoint} · {keys} key{}", if keys == 1 { "" } else { "s" }),
    }
}

fn credential_summary(f: &AuthFileItem) -> ProviderSummary {
    let cooling = f.cooldowns.as_ref().is_some_and(|c| !c.is_empty());
    let failing = f.unavailable || f.status.as_deref().is_some_and(|st| st.eq_ignore_ascii_case("error"));
    let status = if f.disabled {
        Tone::Neutral
    } else if failing {
        Tone::Err
    } else if cooling {
        Tone::Warn
    } else {
        Tone::Ok
    };
    let detail = f
        .status_message
        .clone()
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| f.name.clone());
    ProviderSummary {
        id: ProviderRef::File { name: f.name.clone() }.encode(),
        brand: f.provider_key(),
        label: f.display_name(),
        method: AuthMethod::AuthFile,
        disabled: f.disabled,
        status,
        detail,
    }
}

fn load_providers(s: &mut AppState) {
    let started = spawn_tab_api(
        s,
        |c| async move {
            let groups = config::get_config(&c).await.map(|doc| providers::providers_from_config(&doc.value));
            let creds = quotas::list_credentials(&c).await;
            (groups, creds)
        },
        |s, _, (groups, creds)| {
            let st = &mut s.settings;
            st.loading = false;
            let mut list = Vec::new();
            let mut error = None;
            match groups {
                Ok(groups) => list.extend(groups.iter().map(group_summary)),
                Err(e) => error = err_text(&e),
            }
            match creds {
                Ok(files) => list.extend(files.iter().map(credential_summary)),
                Err(e) => error = error.or_else(|| err_text(&e)),
            }
            st.providers = list;
            st.error = error;
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn load_proxy_keys(s: &mut AppState) {
    let started = spawn_tab_api(
        s,
        |c| async move { config::list_api_keys(&c).await },
        |s, _, r| {
            s.settings.loading = false;
            match r {
                Ok(keys) => {
                    s.settings.proxy_keys = keys;
                    s.settings.error = None;
                }
                Err(e) => s.settings.error = err_text(&e),
            }
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn read_bool(v: &Value, path: &[&str]) -> Option<bool> {
    let mut cur = v;
    for k in path {
        cur = cur.as_object()?.get(*k)?;
    }
    match cur {
        Value::Bool(b) => Some(*b),
        Value::String(s) => Some(s.trim().eq_ignore_ascii_case("true")),
        _ => None,
    }
}

fn read_value<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |cur, k| cur.as_object()?.get(*k))
}

/// Copies the structured fields of a v8 config document into Settings state.
fn apply_config_fields(s: &mut AppState, value: &Value) {
    let st = &mut s.settings;
    st.debug = read_bool(value, &["observability", "logs", "debug"]).unwrap_or(false);
    st.request_log = read_bool(value, &["observability", "logs", "request-log"]).unwrap_or(false);
    st.logging_to_file = read_bool(value, &["observability", "logs", "logging-to-file"]).unwrap_or(false);
    st.ws_auth = read_bool(value, &["oauth", "providers", "aistudio", "ws-auth"]).unwrap_or(true);
    st.force_model_prefix = read_bool(value, &["routing", "force-model-prefix"]).unwrap_or(false);
    st.request_retry = read_value(value, &["routing", "retry", "request-retry"])
        .and_then(Value::as_i64)
        .map(|n| n.clamp(0, 99) as u32)
        .unwrap_or(3);
    let proxy = read_value(value, &["requests", "proxy-url"]).and_then(Value::as_str).unwrap_or("");
    st.proxy_url = rune::TextEdit::new(proxy);
}

fn load_config(s: &mut AppState) {
    let started = spawn_tab_api(
        s,
        |c| async move {
            let doc = config::get_config(&c).await;
            let yaml = config::get_config_yaml(&c).await;
            (doc, yaml)
        },
        |s, _, (doc, yaml)| {
            s.settings.loading = false;
            let mut error = None;
            let mut etag = None;
            match doc {
                Ok(doc) => {
                    apply_config_fields(s, &doc.value);
                    etag = doc.etag;
                    // Real server values are on screen: saving can no longer write defaults.
                    s.settings.config_loaded = true;
                }
                Err(e) => error = err_text(&e),
            }
            match yaml {
                Ok((text, yaml_etag)) => {
                    s.settings.config_yaml = rune::TextEdit::new(&text);
                    s.settings.config_saved = text;
                    etag = yaml_etag.or(etag);
                }
                Err(e) => error = error.or_else(|| err_text(&e)),
            }
            s.settings.config_etag = etag;
            s.settings.error = error;
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn to_model_entry(m: crate::api::types::ModelEntry) -> ModelEntry {
    let owned_by = m.owned_by.unwrap_or_default();
    let provider = if owned_by.is_empty() { infer_provider(&m.id).to_owned() } else { owned_by.clone() };
    ModelEntry { id: m.id, owned_by, provider }
}

fn infer_provider(id: &str) -> &'static str {
    let id = id.to_ascii_lowercase();
    if id.starts_with("claude") {
        "anthropic"
    } else if id.starts_with("gpt") || id.starts_with("o1") || id.starts_with("o3") || id.starts_with("o4") || id.contains("codex") {
        "openai"
    } else if id.starts_with("gemini") || id.starts_with("gemma") {
        "google"
    } else if id.starts_with("grok") {
        "xai"
    } else if id.starts_with("kimi") {
        "moonshot"
    } else {
        "other"
    }
}

fn load_models(s: &mut AppState) {
    let started = spawn_tab_api(
        s,
        |c| async move {
            // `/v1/models` authenticates with a proxy client key, never the management key.
            let keys = config::list_api_keys(&c).await.unwrap_or_default();
            config::fetch_public_models(&c, keys.first().map(String::as_str)).await
        },
        |s, _, r| {
            s.settings.loading = false;
            match r {
                Ok(models) => {
                    s.settings.models = models.into_iter().map(to_model_entry).collect();
                    s.settings.error = None;
                }
                Err(e) => s.settings.error = err_text(&e),
            }
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn plugin_info(p: PluginEntry) -> PluginInfo {
    PluginInfo {
        name: if p.name.is_empty() { p.id.clone() } else { p.name },
        id: p.id,
        version: p.version,
        enabled: p.enabled,
        // Whether the backend registered (loaded) the plugin; shown as Registered / Not loaded.
        trusted: p.registered,
    }
}

fn load_plugins(s: &mut AppState) {
    let started = spawn_tab_api(
        s,
        |c| async move { plugins::list_plugins(&c).await },
        |s, _, r| {
            s.settings.loading = false;
            match r {
                Ok(list) => {
                    s.settings.plugins = list.plugins.into_iter().map(plugin_info).collect();
                    s.settings.error = None;
                }
                Err(e) => s.settings.error = err_text(&e),
            }
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

// ---------------------------------------------------------------------------------------------
// Provider actions
// ---------------------------------------------------------------------------------------------

fn toggle_provider(s: &mut AppState, id: &str) {
    let Some(target) = ProviderRef::parse(id) else { return };
    let Some(current) = s.settings.providers.iter().find(|p| p.id == id) else { return };
    let disable = !current.disabled;
    let label = current.label.clone();
    spawn_api(
        s,
        move |c| async move {
            match target {
                ProviderRef::Group { family, index, name } => {
                    let guard = c.guard();
                    let groups = providers::list_provider_groups(&c, &family).await?;
                    guard.check()?;
                    let mut entry = groups
                        .get(index)
                        .and_then(|g| providers::normalize_provider_group(&family, index, g))
                        .filter(|e| e.name == name)
                        .ok_or_else(|| ApiError::Conflict("the provider changed; refresh and try again".into()))?;
                    entry.disabled = disable;
                    providers::update_provider(&c, &name, &entry).await
                }
                ProviderRef::File { name } => providers::toggle_credential_status(&c, &name, disable, None).await,
            }
        },
        move |s, _, r| {
            match r {
                Ok(()) => {
                    s.toast(Tone::Ok, format!("{label} {}", if disable { "disabled" } else { "enabled" }));
                    load_providers(s);
                }
                Err(e) => {
                    if let Some(msg) = err_text(&e) {
                        s.toast(Tone::Err, msg);
                    }
                }
            }
            true
        },
    );
}

fn delete_provider(s: &mut AppState, id: &str) {
    s.settings.confirm_delete = None;
    let Some(target) = ProviderRef::parse(id) else { return };
    let label = s.settings.providers.iter().find(|p| p.id == id).map(|p| p.label.clone()).unwrap_or_default();
    spawn_api(
        s,
        move |c| async move {
            match target {
                ProviderRef::Group { family, index, name } => {
                    providers::delete_provider(&c, &family, index, &name).await.map(|_| None)
                }
                ProviderRef::File { name } => providers::delete_credentials(&c, &[name]).await.map(|r| {
                    r.failed.first().map(|f| if f.error.is_empty() { f.name.clone() } else { f.error.clone() })
                }),
            }
        },
        move |s, _, r| {
            match r {
                Ok(None) => {
                    s.toast(Tone::Ok, format!("Deleted {label}"));
                    load_providers(s);
                }
                Ok(Some(failure)) => s.toast(Tone::Err, format!("Delete failed: {failure}")),
                Err(e) => {
                    if let Some(msg) = err_text(&e) {
                        s.toast(Tone::Err, msg);
                    }
                }
            }
            true
        },
    );
}

fn refresh_credential(s: &mut AppState, name: String) {
    spawn_api(
        s,
        {
            let name = name.clone();
            move |c| async move { providers::refresh_credential(&c, &name, None).await }
        },
        move |s, _, r| {
            match r {
                Ok(()) => {
                    s.toast(Tone::Ok, format!("Refreshed {name}"));
                    load_providers(s);
                }
                Err(e) => {
                    if let Some(msg) = err_text(&e) {
                        s.toast(Tone::Err, msg);
                    }
                }
            }
            true
        },
    );
}

// ---------------------------------------------------------------------------------------------
// Quick-Add actions
// ---------------------------------------------------------------------------------------------

fn pick_brand(s: &mut AppState, id: &'static str) {
    let qa = &mut s.settings.quick_add;
    if qa.brand == Some(id) {
        return;
    }
    let methods = find_brand(id).map(|b| b.methods).unwrap_or(API_KEY_ONLY);
    // Abandon any OAuth flow for the previous brand (an in-flight start is dropped on arrival).
    bump_oauth_flow();
    if let Some(state) = qa.oauth_state.take() {
        spawn_api(s, move |c| async move { providers::oauth_cancel(&c, &state).await }, |_, _, _| false);
    }
    let qa = &mut s.settings.quick_add;
    qa.brand = Some(id);
    qa.method = methods.first().copied().unwrap_or(AuthMethod::ApiKey);
    qa.test_result = None;
    qa.error = None;
    qa.oauth_url = None;
    qa.oauth_state = None;
    qa.busy = false;
}

fn qa_fail(s: &mut AppState, msg: impl Into<String>) {
    s.settings.quick_add.busy = false;
    s.settings.quick_add.error = Some(msg.into());
}

fn start_oauth(s: &mut AppState) {
    let Some(brand) = selected_brand(s) else { return };
    if s.settings.quick_add.busy || s.settings.quick_add.oauth_state.is_some() {
        return;
    }
    let provider = brand.id.to_owned();
    let brand_id = brand.id;
    let flow = bump_oauth_flow();
    s.settings.quick_add.error = None;
    s.settings.quick_add.test_result = None;
    let started = spawn_api(
        s,
        move |c| async move { providers::oauth_start(&c, &provider, None).await },
        move |s, tx, r| {
            // The user switched brand or method (or cancelled) while the URL was requested:
            // never open a browser tab or start polling for an abandoned flow.
            let qa = &s.settings.quick_add;
            if oauth_flow() != flow || qa.brand != Some(brand_id) || qa.method != AuthMethod::OAuth {
                if let Ok(start) = r
                    && let Some(state) = start.state
                {
                    spawn_api(s, move |c| async move { providers::oauth_cancel(&c, &state).await }, |_, _, _| false);
                }
                return false;
            }
            match r {
                Ok(start) if !start.url.is_empty() => {
                    let qa = &mut s.settings.quick_add;
                    qa.oauth_url = Some(start.url.clone());
                    qa.oauth_state = start.state.clone();
                    qa.test_result = start.user_code.map(|code| format!("Device code: {code}"));
                    let _ = tx.open_url(&start.url);
                    match start.state {
                        Some(state) => poll_oauth(s, state),
                        None => qa_fail(s, "The backend did not return an OAuth state to poll."),
                    }
                }
                Ok(_) => qa_fail(s, "The backend returned no authorization URL."),
                Err(e) => match err_text(&e) {
                    Some(msg) => qa_fail(s, msg),
                    None => s.settings.quick_add.busy = false,
                },
            }
            true
        },
    );
    if started {
        s.settings.quick_add.busy = true;
    }
}

/// Polls `/oauth/status` until the login finishes, fails, or the flow is cancelled/replaced
/// (the stored `oauth_state` no longer matches).
fn poll_oauth(s: &mut AppState, state: String) {
    let poll_state = state.clone();
    spawn_api(
        s,
        move |c| async move {
            sleep_ms(OAUTH_POLL_MS).await;
            providers::oauth_status(&c, &poll_state).await
        },
        move |s, _, r| {
            if s.settings.quick_add.oauth_state.as_deref() != Some(state.as_str()) {
                return false;
            }
            match r {
                Ok(OAuthStatus::Wait) => {
                    poll_oauth(s, state);
                    false
                }
                Ok(OAuthStatus::Ok) => {
                    finish_oauth(s);
                    true
                }
                Ok(OAuthStatus::Error(msg)) => {
                    let qa = &mut s.settings.quick_add;
                    qa.oauth_state = None;
                    qa_fail(s, format!("OAuth failed: {msg}"));
                    true
                }
                Err(e) => {
                    s.settings.quick_add.oauth_state = None;
                    match err_text(&e) {
                        Some(msg) => qa_fail(s, msg),
                        None => s.settings.quick_add.busy = false,
                    }
                    true
                }
            }
        },
    );
}

/// OAuth succeeded: apply the optional label (as the credential note) and priority to the
/// newest credential of that provider, then reload the list.
fn finish_oauth(s: &mut AppState) {
    let brand = s.settings.quick_add.brand.unwrap_or_default().to_owned();
    let label = trimmed(&s.settings.quick_add.label);
    let priority = trimmed(&s.settings.quick_add.priority).parse::<i64>().ok();
    let name = brand_name(&brand);
    {
        let qa = &mut s.settings.quick_add;
        qa.busy = false;
        qa.oauth_state = None;
        qa.oauth_url = None;
        qa.error = None;
        qa.test_result = Some(format!("{name} connected"));
    }
    s.toast(Tone::Ok, format!("{name} connected via OAuth"));
    let wants_fields = !label.is_empty() || priority.is_some_and(|p| p != 1);
    if !wants_fields {
        load_providers(s);
        return;
    }
    spawn_api(
        s,
        move |c| async move {
            let files = quotas::list_credentials(&c).await?;
            let newest = files
                .into_iter()
                .filter(|f| f.provider_key() == brand || f.provider_key().starts_with(&brand))
                .max_by_key(|f| f.modified.unwrap_or(0));
            let Some(file) = newest else { return Ok(()) };
            let mut fields = Map::new();
            if !label.is_empty() {
                fields.insert("note".into(), json!(label));
            }
            if let Some(p) = priority {
                fields.insert("priority".into(), json!(p));
            }
            providers::patch_credential_fields(&c, &file.name, &fields).await
        },
        |s, _, r: Result<(), ApiError>| {
            if let Err(e) = r
                && let Some(msg) = err_text(&e)
            {
                s.toast(Tone::Warn, format!("Connected, but label/priority were not saved: {msg}"));
            }
            load_providers(s);
            true
        },
    );
}

fn cancel_oauth(s: &mut AppState) {
    bump_oauth_flow();
    let state = s.settings.quick_add.oauth_state.take();
    let qa = &mut s.settings.quick_add;
    qa.oauth_url = None;
    qa.busy = false;
    qa.test_result = None;
    if let Some(state) = state {
        spawn_api(s, move |c| async move { providers::oauth_cancel(&c, &state).await }, |_, _, _| false);
    }
}

/// Validates the API-key form and builds the provider group it describes.
fn api_key_entry(s: &AppState) -> Result<(ProviderEntry, &'static ProviderDescriptor), String> {
    let qa = &s.settings.quick_add;
    let brand = selected_brand(s).ok_or("Pick a provider brand first.")?;
    let d = descriptor_for(brand.id).ok_or_else(|| format!("{} has no API-key settings.", brand.name))?;
    let family = family_for(brand.id).unwrap_or("openai-compatibility");
    let api_key = trimmed(&qa.api_key);
    if api_key.is_empty() {
        return Err("Enter an API key.".into());
    }
    let presets = sponsor_presets(brand.id);
    // Sponsors always carry an endpoint (their preset unless one was typed); other brands only
    // when their descriptor takes one.
    let base_url = if d.supports_base_url || !presets.is_empty() {
        non_empty(trimmed(&qa.base_url)).or_else(|| presets.first().map(|(_, url)| (*url).to_owned()))
    } else {
        None
    };
    // `openai-compatibility` has no default endpoint: never save or test one without a URL.
    if (d.base_url_required || family == "openai-compatibility") && base_url.is_none() {
        return Err(format!("{} needs a base URL.", brand.name));
    }
    let name = if d.supports_name {
        trimmed(&qa.label)
    } else if !presets.is_empty() {
        // Sponsor groups are named after their brand id, as the web UI does.
        brand.id.to_owned()
    } else {
        String::new()
    };
    let priority = match trimmed(&qa.priority) {
        p if p.is_empty() => None,
        p => Some(p.parse::<i64>().map_err(|_| "Priority must be a whole number.".to_owned())?),
    };
    let mut key_extra = Map::new();
    if d.supports_websockets && qa.websockets {
        key_extra.insert("websockets".into(), json!(true));
    }
    if d.supports_cloak && qa.cloak {
        key_extra.insert("cloak".into(), json!({ "mode": "auto" }));
    }
    let entry = ProviderEntry {
        family: family.to_owned(),
        name,
        base_url,
        prefix: if d.supports_prefix { non_empty(trimmed(&qa.prefix)) } else { None },
        priority: if d.supports_priority { priority } else { None },
        proxy_url: if d.supports_proxy_url { non_empty(trimmed(&qa.proxy_url)) } else { None },
        keys: vec![ProviderKeyEntry { api_key, extra: key_extra, ..Default::default() }],
        ..Default::default()
    };
    Ok((entry, d))
}

fn test_connection(s: &mut AppState) {
    let (entry, d) = match api_key_entry(s) {
        Ok(v) => v,
        Err(msg) => return qa_fail(s, msg),
    };
    let test_model = if d.supports_test_model { trimmed(&s.settings.quick_add.test_model) } else { String::new() };
    let base_url = entry
        .base_url
        .clone()
        .or_else(|| default_base_url(&entry.family).map(str::to_owned))
        .unwrap_or_default();
    if base_url.is_empty() {
        return qa_fail(s, "Enter a base URL to test this provider.");
    }
    let req = providers::ProviderTestRequest {
        family: entry.family.clone(),
        base_url,
        api_key: entry.keys.first().map(|k| k.api_key.clone()),
        proxy_url: entry.proxy_url.clone(),
        ..Default::default()
    };
    s.settings.quick_add.error = None;
    s.settings.quick_add.test_result = None;
    let started = spawn_api(
        s,
        move |c| async move { providers::test_provider(&c, &req).await },
        move |s, _, r| {
            let qa = &mut s.settings.quick_add;
            qa.busy = false;
            match r {
                Ok(res) if res.ok => {
                    let mut line = format!("✓ Connected · {}", res.message);
                    if !test_model.is_empty() {
                        let found = res.models.iter().any(|m| m.eq_ignore_ascii_case(&test_model));
                        line.push_str(&format!(
                            " · {test_model} {}",
                            if found { "available" } else { "not listed" }
                        ));
                    }
                    qa.test_result = Some(line);
                }
                Ok(res) => qa.error = Some(format!("Test failed: {}", res.message)),
                Err(e) => qa.error = err_text(&e),
            }
            true
        },
    );
    if started {
        s.settings.quick_add.busy = true;
    }
}

fn save_api_key_provider(s: &mut AppState) {
    let (entry, _) = match api_key_entry(s) {
        Ok(v) => v,
        Err(msg) => return qa_fail(s, msg),
    };
    let brand = brand_name(s.settings.quick_add.brand.unwrap_or_default());
    s.settings.quick_add.error = None;
    let started = spawn_api(
        s,
        move |c| async move { providers::add_provider(&c, &entry).await },
        move |s, _, r| {
            match r {
                Ok(()) => {
                    let keep = s.settings.quick_add.brand;
                    s.settings.quick_add.reset();
                    s.settings.quick_add.open = true;
                    if let Some(id) = keep {
                        s.settings.quick_add.brand = Some(id);
                        s.settings.quick_add.method = AuthMethod::ApiKey;
                    }
                    s.settings.quick_add.test_result = Some(format!("✓ {brand} provider saved"));
                    s.toast(Tone::Ok, format!("{brand} provider saved"));
                    load_providers(s);
                }
                Err(e) => match err_text(&e) {
                    Some(msg) => qa_fail(s, msg),
                    None => s.settings.quick_add.busy = false,
                },
            }
            true
        },
    );
    if started {
        s.settings.quick_add.busy = true;
    }
}

fn import_auth_file(s: &mut AppState) {
    let Some(brand) = selected_brand(s) else { return };
    let qa = &s.settings.quick_add;
    let pasted = qa.auth_file_paste.text.trim().to_owned();
    let content = if pasted.is_empty() {
        qa.auth_file.as_ref().map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default()
    } else {
        pasted
    };
    if content.trim().is_empty() {
        return qa_fail(s, "Paste the auth file JSON first.");
    }
    if let Err(e) = serde_json::from_str::<Value>(&content) {
        return qa_fail(s, format!("Not valid JSON: {e}"));
    }
    let mut file_name = trimmed(&qa.label);
    if file_name.is_empty() {
        file_name = qa.auth_file.as_ref().map(|(n, _)| n.clone()).unwrap_or_else(|| format!("{}-auth", brand.id));
    }
    if !file_name.to_ascii_lowercase().ends_with(".json") {
        file_name.push_str(".json");
    }
    let vertex = brand.id == "vertex";
    s.settings.quick_add.error = None;
    let started = spawn_api(
        s,
        {
            let file_name = file_name.clone();
            move |c| async move {
                if vertex {
                    providers::import_vertex_credential(&c, &file_name, &content).await.map(|_| None)
                } else {
                    providers::import_auth_files(&c, &[(file_name, content)])
                        .await
                        .map(|r| r.failed.first().map(|f| f.error.clone()))
                }
            }
        },
        move |s, _, r| {
            match r {
                Ok(None) => {
                    let qa = &mut s.settings.quick_add;
                    qa.busy = false;
                    qa.auth_file = None;
                    qa.auth_file_paste = rune::TextEdit::new("");
                    qa.label = rune::TextEdit::new("");
                    qa.test_result = Some(format!("✓ Imported {file_name}"));
                    s.toast(Tone::Ok, format!("Imported {file_name}"));
                    load_providers(s);
                }
                Ok(Some(failure)) => qa_fail(s, format!("Import failed: {failure}")),
                Err(e) => match err_text(&e) {
                    Some(msg) => qa_fail(s, msg),
                    None => s.settings.quick_add.busy = false,
                },
            }
            true
        },
    );
    if started {
        s.settings.quick_add.busy = true;
    }
}

// ---------------------------------------------------------------------------------------------
// Proxy keys, config, models, plugins, backup actions
// ---------------------------------------------------------------------------------------------

fn add_proxy_key(s: &mut AppState) {
    let key = trimmed(&s.settings.new_proxy_key);
    if key.is_empty() {
        s.settings.error = Some("Enter a key to add.".into());
        return;
    }
    if s.settings.proxy_keys.contains(&key) {
        s.settings.error = Some("That key already exists.".into());
        return;
    }
    spawn_api(
        s,
        move |c| async move { config::add_api_key(&c, &key).await },
        |s, _, r| {
            match r {
                Ok(()) => {
                    s.settings.new_proxy_key = rune::TextEdit::new("");
                    s.settings.error = None;
                    s.toast(Tone::Ok, "Proxy key added");
                    load_proxy_keys(s);
                }
                Err(e) => s.settings.error = err_text(&e),
            }
            true
        },
    );
}

fn delete_proxy_key(s: &mut AppState, index: usize) {
    s.settings.confirm_delete = None;
    spawn_api(
        s,
        move |c| async move { config::delete_api_key(&c, index).await },
        |s, _, r| {
            match r {
                Ok(()) => {
                    s.toast(Tone::Ok, "Proxy key deleted");
                    load_proxy_keys(s);
                }
                Err(e) => s.settings.error = err_text(&e),
            }
            true
        },
    );
}

fn config_patch(s: &AppState) -> Value {
    let st = &s.settings;
    json!({
        "observability": { "logs": {
            "debug": st.debug,
            "request-log": st.request_log,
            "logging-to-file": st.logging_to_file,
        }},
        "oauth": { "providers": { "aistudio": { "ws-auth": st.ws_auth } } },
        "routing": {
            "force-model-prefix": st.force_model_prefix,
            "retry": { "request-retry": st.request_retry },
        },
        "requests": { "proxy-url": st.proxy_url.text.trim() },
    })
}

fn config_saved(s: &mut AppState, r: Result<(), ApiError>, what: &str) {
    s.settings.loading = false;
    match r {
        Ok(()) => {
            s.settings.error = None;
            s.toast(Tone::Ok, format!("{what} saved"));
            load_config(s);
        }
        Err(ApiError::Conflict(msg)) => {
            s.settings.error = Some(format!("Modified elsewhere: {msg} Use Reload to fetch the latest config."));
        }
        Err(e) => s.settings.error = err_text(&e),
    }
}

fn save_structured_config(s: &mut AppState) {
    if !s.settings.config_loaded {
        s.settings.error = Some("Load the server config before saving, so defaults never overwrite it.".into());
        return;
    }
    let patch = config_patch(s);
    let etag = s.settings.config_etag.clone();
    let started = spawn_api(
        s,
        move |c| async move { config::patch_config(&c, &patch, etag.as_deref()).await },
        |s, _, r| {
            config_saved(s, r, "Config");
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn save_yaml(s: &mut AppState) {
    if !s.settings.config_loaded {
        s.settings.error = Some("Load the server config before saving, so defaults never overwrite it.".into());
        return;
    }
    let yaml = s.settings.config_yaml.text.clone();
    if let Err(e) = config::yaml_to_json(&yaml) {
        s.settings.error = Some(e.to_string());
        return;
    }
    let etag = s.settings.config_etag.clone();
    let started = spawn_api(
        s,
        move |c| async move { config::put_config_yaml(&c, &yaml, etag.as_deref()).await },
        |s, _, r| {
            config_saved(s, r, "YAML");
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn sync_catalog(s: &mut AppState) {
    let started = spawn_api(
        s,
        |c| async move { config::refresh_catalog(&c).await },
        |s, _, r| {
            s.settings.loading = false;
            match r {
                Ok(changed) if changed.is_empty() => s.toast(Tone::Info, "Catalog already up to date"),
                Ok(changed) => s.toast(Tone::Ok, format!("Catalog synced: {}", changed.join(", "))),
                Err(e) => s.settings.error = err_text(&e),
            }
            load_models(s);
            true
        },
    );
    if started {
        s.settings.loading = true;
    }
}

fn toggle_plugin(s: &mut AppState, id: String, enable: bool) {
    spawn_api(
        s,
        {
            let id = id.clone();
            move |c| async move { plugins::set_plugin_enabled(&c, &id, enable).await }
        },
        move |s, _, r| {
            match r {
                Ok(()) => {
                    if let Some(p) = s.settings.plugins.iter_mut().find(|p| p.id == id) {
                        p.enabled = enable;
                    }
                    s.toast(Tone::Ok, format!("{id} {}", if enable { "enabled" } else { "disabled" }));
                }
                Err(e) => {
                    if let Some(msg) = err_text(&e) {
                        s.toast(Tone::Err, msg);
                    }
                }
            }
            true
        },
    );
}

fn export_bundle(s: &mut AppState) {
    let redact = !s.settings.backup.include_secrets;
    s.settings.backup.error = None;
    let started = spawn_api(
        s,
        move |c| async move {
            let doc = config::get_config(&c).await.map_err(|e| err_text(&e))?;
            let snap = WorkspaceSnapshot::from_config(&doc.value);
            bundle::export_workspace_bundle(&doc, &snap.routing, &snap.providers, redact)
                .map_err(|e| Some(e.to_string()))
        },
        move |s, tx, r: Result<String, Option<String>>| {
            let b = &mut s.settings.backup;
            b.exporting = false;
            match r {
                Ok(json) => {
                    let file = bundle::export_filename("workspace", "json", now_ms());
                    let redacted = bundle::parse_workspace_bundle(&json).map(|b| b.redacted_fields).unwrap_or(0);
                    let size = format!("{:.1} KB", json.len() as f64 / 1024.0);
                    let secrets = if redact {
                        format!("secrets redacted ({redacted} fields)")
                    } else {
                        "includes secrets — store it safely".to_owned()
                    };
                    #[cfg(target_arch = "wasm32")]
                    let delivered = match bundle::trigger_browser_download(&file, "application/json", &json) {
                        Ok(()) => "downloaded".to_owned(),
                        Err(e) => {
                            tx.copy(json.clone());
                            format!("download failed ({e}); copied to clipboard")
                        }
                    };
                    #[cfg(not(target_arch = "wasm32"))]
                    let delivered = {
                        tx.copy(json.clone());
                        "copied to clipboard".to_owned()
                    };
                    b.last_export = Some(format!("{file} · {size} · {secrets} · {delivered}"));
                }
                Err(Some(msg)) => b.error = Some(msg),
                Err(None) => {}
            }
            true
        },
    );
    if started {
        s.settings.backup.exporting = true;
    }
}

fn change_mark(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "+",
        ChangeKind::Removed => "-",
        ChangeKind::Changed => "~",
        ChangeKind::Unchanged => "=",
    }
}

/// Flattens a dry-run diff into display lines (`+` added, `-` removed, `~` changed, `!` warning).
fn diff_lines(diff: &WorkspaceImportDiff) -> Vec<String> {
    let mut out = Vec::new();
    for p in diff.providers.iter().filter(|p| p.kind != ChangeKind::Unchanged) {
        let mut line = format!("{} provider {}", change_mark(p.kind), p.identity);
        if !p.fields.is_empty() {
            line.push_str(&format!(" ({})", p.fields.join(", ")));
        }
        if p.redacted_secrets > 0 {
            line.push_str(&format!(" · {} redacted secret(s) keep current values", p.redacted_secrets));
        }
        out.push(line);
    }
    for r in &diff.routing_changes {
        out.push(format!("~ routing.{}: {} → {}", r.field, r.from, r.to));
    }
    for c in &diff.config_changes {
        out.push(format!("{} config {}", change_mark(c.kind), c.path));
    }
    for path in &diff.redacted_paths {
        out.push(format!("! redacted placeholder at {path}: the current value is kept"));
    }
    for w in &diff.warnings {
        out.push(format!("! {w}"));
    }
    out
}

fn diff_summary(diff: &WorkspaceImportDiff) -> String {
    if !diff.has_changes() {
        return format!("No changes: the bundle from {} matches this server.", diff.exported_at);
    }
    let unchanged = diff.count(ChangeKind::Unchanged);
    format!(
        "Bundle from {}{} · providers +{} −{} ~{} ({} unchanged) · {} routing · {} config change(s). Nothing has been written.",
        diff.exported_at,
        if diff.redacted { " (redacted)" } else { "" },
        diff.count(ChangeKind::Added),
        diff.count(ChangeKind::Removed),
        diff.count(ChangeKind::Changed),
        unchanged,
        diff.routing_changes.len(),
        diff.config_changes.len(),
    )
}

fn preview_import(s: &mut AppState) {
    let raw = s.settings.backup.import_input.text.clone();
    if raw.trim().is_empty() {
        s.settings.backup.error = Some("Paste a workspace bundle JSON first.".into());
        return;
    }
    s.settings.backup.error = None;
    let started = spawn_api(
        s,
        move |c| async move {
            let doc = config::get_config(&c).await.map_err(|e| err_text(&e))?;
            let snap = WorkspaceSnapshot::from_config(&doc.value);
            bundle::preview_workspace_import(&snap, &raw).map_err(|e| Some(e.to_string()))
        },
        |s, _, r: Result<WorkspaceImportDiff, Option<String>>| {
            let b = &mut s.settings.backup;
            b.importing = false;
            match r {
                Ok(diff) => {
                    b.diff_lines = diff_lines(&diff);
                    b.import_preview = Some(diff_summary(&diff));
                }
                Err(Some(msg)) => {
                    b.diff_lines.clear();
                    b.import_preview = None;
                    b.error = Some(msg);
                }
                Err(None) => {}
            }
            true
        },
    );
    if started {
        s.settings.backup.importing = true;
    }
}

// ---------------------------------------------------------------------------------------------
// View helpers
// ---------------------------------------------------------------------------------------------

fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "•".repeat(chars.len().max(4));
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••••{tail}")
}

fn tone_label(tone: Tone) -> &'static str {
    match tone {
        Tone::Ok => "Healthy",
        Tone::Warn => "Attention",
        Tone::Err => "Error",
        Tone::Info => "Info",
        Tone::Neutral => "Disabled",
    }
}

fn caption(t: &Theme, s: impl Into<String>) -> El {
    text(s.into()).font(ty::SMALL).color(t.p.text_muted).wrap()
}

fn error_banner(t: &Theme, key: &str, msg: &str) -> El {
    let c = t.p.tone(Tone::Err);
    row()
        .key(key.to_owned())
        .w_full()
        .padding(10.0)
        .radius(metrics::CONTROL_RADIUS)
        .fill(c.bg)
        .border(metrics::BORDER, c.border)
        .child(text(msg.to_owned()).font(ty::SMALL).color(c.fg).wrap().role("alert"))
}

fn ok_banner(t: &Theme, key: &str, msg: &str) -> El {
    let c = t.p.tone(Tone::Ok);
    row()
        .key(key.to_owned())
        .w_full()
        .padding(10.0)
        .radius(metrics::CONTROL_RADIUS)
        .fill(c.bg)
        .border(metrics::BORDER, c.border)
        .child(text(msg.to_owned()).font(ty::SMALL).color(c.fg).wrap())
}

fn labeled(t: &Theme, label: &str, control: El) -> El {
    Field::new().label(label).control(control).build(&t.k)
}

fn input(
    t: &Theme,
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    bind: fn(&mut AppState) -> &mut rune::TextEdit,
) -> El {
    labeled(
        t,
        label,
        TextInput::new(edit)
            .label(label)
            .placeholder(placeholder)
            .width(None)
            .on_edit(bind)
            .build(&t.k)
            .key(key.to_owned()),
    )
}

fn secret_input(
    t: &Theme,
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    bind: fn(&mut AppState) -> &mut rune::TextEdit,
) -> El {
    labeled(
        t,
        label,
        TextInput::new(edit)
            .label(label)
            .placeholder(placeholder)
            .width(None)
            .secure()
            .on_edit(bind)
            .build(&t.k)
            .key(key.to_owned()),
    )
}

fn form_grid(children: Vec<El>) -> El {
    col().w_full().auto_fit_columns(220.0).gap(12.0).children(children)
}

// ---------------------------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------------------------

fn tab_label(s: &AppState, tab: SettingsTab) -> String {
    let st = &s.settings;
    match tab {
        SettingsTab::Providers => format!("Providers ({})", st.providers.len()),
        SettingsTab::ProxyKeys => format!("Proxy keys ({})", st.proxy_keys.len()),
        SettingsTab::Plugins => format!("Plugins ({})", st.plugins.len()),
        other => other.title().to_owned(),
    }
}

fn sub_nav(s: &AppState, t: &Theme, current: SettingsTab) -> El {
    let p = &t.p;
    let mut nav = col()
        .key("settings-nav")
        .w(200.0)
        .gap(2.0)
        .padding(6.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .role("tablist")
        .label("Settings sections");
    for tab in visible_tabs(s) {
        let active = current == tab;
        let mut item = row()
            .key(format!("settings-nav-{}", tab.slug()))
            .w_full()
            .h(metrics::NAV_ROW_H)
            .px(10.0)
            .center_y()
            .radius(metrics::CONTROL_RADIUS)
            .role("tab")
            .label(tab_label(s, tab))
            .focusable(true)
            .hover(p.hover)
            .press(p.press)
            .on_press(move |s: &mut AppState| open_tab(s, tab))
            .child(
                text(tab_label(s, tab))
                    .font(if active { ty::BODY_MEDIUM } else { ty::BODY })
                    .color(if active { p.accent_text } else { p.text_muted })
                    .truncate(),
            );
        if active {
            item = item.fill(p.accent_soft).current(Current::Page);
        }
        nav = nav.child(item);
    }
    nav
}

pub fn view(s: &AppState, _cx: &mut rune::Cx<AppState>, t: &Theme, _layer: &mut Vec<El>) -> El {
    // A tab hidden by backend support falls back to Providers.
    let tab = if visible_tabs(s).contains(&s.settings.tab) { s.settings.tab } else { SettingsTab::Providers };

    let toolbar = row()
        .gap(8.0)
        .center_y()
        .child(
            Button::new(if s.settings.loading { "Loading…" } else { "Refresh" })
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Neutral)
                .disabled(s.settings.loading)
                .on_press(load_settings_tab)
                .build(&t.k)
                .key("settings-refresh"),
        )
        .child(
            Button::new("Add provider")
                .icon(&icons::PLUS)
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| {
                    if s.settings.tab != SettingsTab::Providers || !s.route.is_settings() {
                        open_tab(s, SettingsTab::Providers);
                    }
                    // Open (or keep open) the Quick-Add card; an in-progress draft is kept.
                    s.settings.quick_add.open = true;
                })
                .build(&t.k)
                .key("settings-add-provider"),
        );

    let mut content = col().key("settings-content").grow(1.0).min_w(0.0).gap(12.0);
    if let Some(err) = &s.settings.error {
        content = content.child(error_banner(t, "settings-error", err));
    }
    content = match tab {
        SettingsTab::Providers => content.child(quick_add_card(s, t)).child(providers_card(s, t)),
        SettingsTab::ProxyKeys => content.child(proxy_keys_card(s, t)).child(quick_connect_card(s, t)),
        SettingsTab::ProxyConfig => content.child(config_card(s, t)),
        SettingsTab::ModelsCatalog => content.child(models_card(s, t)),
        SettingsTab::Plugins => content.child(plugins_card(s, t)),
        SettingsTab::Backup => content.child(export_card(s, t)).child(import_card(s, t)),
    };

    let body = row().w_full().gap(16.0).items_start().child(sub_nav(s, t, tab)).child(content);
    let route = Route::Settings(tab);
    page(t, "settings", route.title(), route.subtitle(), Some(toolbar), body)
}

// --- Providers ------------------------------------------------------------------------------

fn brand_grid(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let current = s.settings.quick_add.brand;
    let tiles: Vec<El> = all_brands()
        .into_iter()
        .map(|b| {
            let selected = current == Some(b.id);
            let methods = b.methods.iter().map(|m| m.label()).collect::<Vec<_>>().join(" · ");
            let id = b.id;
            col()
                .key(format!("qa-brand-{id}"))
                .min_w(0.0)
                .gap(2.0)
                .padding(10.0)
                .radius(metrics::CONTROL_RADIUS)
                .fill(if selected { p.accent_soft } else { p.raised })
                .border(if selected { 1.5 } else { metrics::BORDER }, if selected { p.accent } else { p.border })
                .role("button")
                .label(if selected { format!("{}, selected", b.name) } else { b.name.to_owned() })
                .focusable(true)
                .hover(p.hover)
                .press(p.press)
                .on_press(move |s: &mut AppState| pick_brand(s, id))
                .child(
                    text(b.name)
                        .font(ty::BODY_MEDIUM)
                        .color(if selected { p.accent_text } else { p.text })
                        .truncate(),
                )
                .child(text(methods).font(ty::CAPTION).color(p.text_faint).truncate())
        })
        .collect();
    col().key("qa-brands").w_full().auto_fit_columns(150.0).gap(8.0).children(tiles)
}

/// Whether the Quick-Add card is expanded: always when nothing is configured yet, otherwise
/// only on request so configured providers stay above the fold.
fn quick_add_expanded(s: &AppState) -> bool {
    s.settings.providers.is_empty() || s.settings.quick_add.open
}

fn quick_add_card(s: &AppState, t: &Theme) -> El {
    let qa = &s.settings.quick_add;
    let brand = selected_brand(s);
    let expanded = quick_add_expanded(s);
    let collapsible = !s.settings.providers.is_empty();
    let mut head = row()
        .key("qa-head")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("Quick-Add provider").font(ty::TITLE).color(t.p.text).role("heading").level(2))
        .child(spacer());
    if collapsible {
        head = head.child(
            Button::new(if expanded { "Collapse" } else { "+ Add provider" })
                .variant(if expanded { ButtonVariant::Ghost } else { ButtonVariant::Outline })
                .expanded(expanded)
                .on_press(|s: &mut AppState| s.settings.quick_add.open = !quick_add_expanded(s))
                .build(&t.k)
                .key("qa-toggle"),
        );
    }
    let mut c = card(t, None).key("qa-card").child(head);
    if !expanded {
        return c.child(caption(t, "Connect another provider with OAuth, an API key or an auth file."));
    }
    c = c
        .child(caption(t, "Pick a brand, then connect with OAuth, an API key or an existing auth file."))
        .child(brand_grid(s, t));

    let Some(brand) = brand else {
        return c.child(caption(t, "Select a brand to continue."));
    };
    let methods = brand.methods;
    let labels: Vec<&str> = methods.iter().map(|m| m.label()).collect();
    let picked = methods.iter().position(|m| *m == qa.method).or(Some(0));
    c = c.child(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(text(format!("Connect {}", brand.name)).font(ty::TITLE).color(t.p.text))
            .child(spacer())
            .child(
                SegmentedControl::new(&labels, picked)
                    .fit()
                    .label("Authentication method")
                    .on_pick(|s: &mut AppState, i, _: &mut Tx| {
                        let methods = selected_brand(s).map(|b| b.methods).unwrap_or(API_KEY_ONLY);
                        if let Some(m) = methods.get(i).copied() {
                            if m == s.settings.quick_add.method {
                                return;
                            }
                            // Leaving OAuth abandons its flow (pending start or sign-in poll).
                            if s.settings.quick_add.method == AuthMethod::OAuth {
                                cancel_oauth(s);
                            }
                            let qa = &mut s.settings.quick_add;
                            qa.method = m;
                            qa.busy = false;
                            qa.error = None;
                            qa.test_result = None;
                        }
                    })
                    .build(&t.k)
                    .key("qa-method"),
            ),
    );
    let method = if methods.contains(&qa.method) { qa.method } else { methods[0] };
    c = c.child(match method {
        AuthMethod::OAuth => oauth_form(s, t, brand),
        AuthMethod::ApiKey => api_key_form(s, t, brand),
        AuthMethod::AuthFile => auth_file_form(s, t, brand),
    });
    if let Some(err) = &qa.error {
        c = c.child(error_banner(t, "qa-error", err));
    }
    if let Some(ok) = &qa.test_result {
        c = c.child(ok_banner(t, "qa-result", ok));
    }
    c
}

fn oauth_form(s: &AppState, t: &Theme, brand: BrandOpt) -> El {
    let qa = &s.settings.quick_add;
    let mut form = col().key("qa-oauth").w_full().gap(12.0).child(form_grid(vec![
        input(t, "qa-label", &qa.label, "Label (optional)", "e.g. Work account", |s| &mut s.settings.quick_add.label),
        input(t, "qa-priority", &qa.priority, "Priority", "1", |s| &mut s.settings.quick_add.priority),
    ]));
    let waiting = qa.oauth_state.is_some();
    let mut actions = row().gap(8.0).center_y().child(
        Button::new(if waiting { "Waiting for sign-in…" } else { "Launch OAuth ->" })
            .variant(ButtonVariant::Contrast)
            .disabled(qa.busy || waiting)
            .on_press(start_oauth)
            .build(&t.k)
            .key("qa-oauth-launch"),
    );
    if waiting {
        actions = actions.child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(cancel_oauth)
                .build(&t.k)
                .key("qa-oauth-cancel"),
        );
    }
    form = form.child(actions);
    if let Some(url) = &qa.oauth_url {
        let link = url.clone();
        let reopen = url.clone();
        form = form.child(
            col()
                .key("qa-oauth-link")
                .w_full()
                .gap(8.0)
                .padding(12.0)
                .radius(metrics::CONTROL_RADIUS)
                .fill(t.p.raised)
                .border(metrics::BORDER, t.p.border)
                .child(caption(t, format!("Finish signing in to {} in the browser tab that opened. This page updates automatically.", brand.name)))
                .child(text(url.clone()).font(ty::MONO_SMALL).color(t.p.text).truncate_middle())
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new("Open link")
                                .variant(ButtonVariant::Outline)
                                .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                                    let _ = tx.open_url(&reopen);
                                })
                                .build(&t.k)
                                .key("qa-oauth-open"),
                        )
                        .child(
                            Button::new("Copy link")
                                .variant(ButtonVariant::Ghost)
                                .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                                    tx.copy(link.clone());
                                    tx.announce("Link copied", rune::LiveRegion::Polite);
                                })
                                .build(&t.k)
                                .key("qa-oauth-copy"),
                        ),
                ),
        );
    }
    form
}

fn api_key_form(s: &AppState, t: &Theme, brand: BrandOpt) -> El {
    let qa = &s.settings.quick_add;
    let Some(d) = descriptor_for(brand.id) else {
        return caption(t, format!("{} has no API-key settings.", brand.name));
    };
    let mut fields = vec![secret_input(t, "qa-api-key", &qa.api_key, "API key", "sk-…", |s| &mut s.settings.quick_add.api_key)];
    let presets = sponsor_presets(brand.id);
    let family = family_for(brand.id).unwrap_or("openai-compatibility");
    let mut preset_row = None;
    if d.supports_base_url || !presets.is_empty() {
        let (label, placeholder) = if let Some((_, url)) = presets.first() {
            ("Base URL (preset)", (*url).to_owned())
        } else if d.base_url_required || family == "openai-compatibility" {
            ("Base URL (required)", "https://api.example.com/v1".to_owned())
        } else {
            (
                "Base URL (optional)",
                default_base_url(family).map_or("https://api.example.com/v1".to_owned(), |u| format!("{u} (default)")),
            )
        };
        fields.push(input(t, "qa-base-url", &qa.base_url, label, &placeholder, |s| &mut s.settings.quick_add.base_url));
        if presets.len() > 1 {
            let current = trimmed(&qa.base_url);
            let mut chips = row().key("qa-presets").gap(6.0).center_y().flex_wrap().child(caption(t, "Endpoint:"));
            for (i, (name, url)) in presets.iter().enumerate() {
                let active = current == *url || (current.is_empty() && i == 0);
                chips = chips.child(
                    Button::new(*name)
                        .variant(if active { ButtonVariant::Contrast } else { ButtonVariant::Outline })
                        .help(*url)
                        .on_press(move |s: &mut AppState| s.settings.quick_add.base_url = rune::TextEdit::new(*url))
                        .build(&t.k)
                        .key(format!("qa-preset-{i}")),
                );
            }
            preset_row = Some(chips);
        }
    }
    if d.supports_name {
        fields.push(input(t, "qa-key-label", &qa.label, "Name (optional)", "auto-named when empty", |s| {
            &mut s.settings.quick_add.label
        }));
    }
    if d.supports_proxy_url {
        fields.push(input(t, "qa-proxy-url", &qa.proxy_url, "Proxy URL (optional)", "socks5://host:1080", |s| {
            &mut s.settings.quick_add.proxy_url
        }));
    }
    if d.supports_prefix {
        fields.push(input(t, "qa-prefix", &qa.prefix, "Model prefix (optional)", "team-a", |s| &mut s.settings.quick_add.prefix));
    }
    if d.supports_priority {
        fields.push(input(t, "qa-key-priority", &qa.priority, "Priority", "1", |s| &mut s.settings.quick_add.priority));
    }
    if d.supports_test_model {
        fields.push(input(t, "qa-test-model", &qa.test_model, "Test model (optional)", "model id to look for", |s| {
            &mut s.settings.quick_add.test_model
        }));
    }
    let mut form = col().key("qa-api").w_full().gap(12.0).child(form_grid(fields));
    if let Some(chips) = preset_row {
        form = form.child(chips);
    }
    let mut switches = row().gap(16.0).center_y();
    let mut any_switch = false;
    if d.supports_cloak {
        any_switch = true;
        switches = switches.child(
            Switch::new(qa.cloak)
                .label("Cloak requests")
                .on_toggle(|s: &mut AppState| s.settings.quick_add.cloak ^= true)
                .build(&t.k)
                .key("qa-cloak"),
        );
    }
    if d.supports_websockets {
        any_switch = true;
        switches = switches.child(
            Switch::new(qa.websockets)
                .label("WebSockets transport")
                .on_toggle(|s: &mut AppState| s.settings.quick_add.websockets ^= true)
                .build(&t.k)
                .key("qa-websockets"),
        );
    }
    if any_switch {
        form = form.child(switches);
    }
    form.child(
        row()
            .gap(8.0)
            .child(
                Button::new("Test Connection")
                    .variant(ButtonVariant::Outline)
                    .disabled(qa.busy)
                    .on_press(test_connection)
                    .build(&t.k)
                    .key("qa-test"),
            )
            .child(
                Button::new(if qa.busy { "Working…" } else { "Save Provider" })
                    .variant(ButtonVariant::Contrast)
                    .disabled(qa.busy)
                    .on_press(save_api_key_provider)
                    .build(&t.k)
                    .key("qa-save"),
            ),
    )
}

fn auth_file_form(s: &AppState, t: &Theme, brand: BrandOpt) -> El {
    let qa = &s.settings.quick_add;
    let hint = if brand.id == "vertex" {
        "Paste a Google Cloud service-account JSON key."
    } else {
        "Paste a credential JSON exported from another CLI Proxy API or the provider's CLI."
    };
    col()
        .key("qa-file")
        .w_full()
        .gap(12.0)
        .child(caption(t, hint))
        .child(input(t, "qa-file-name", &qa.label, "File name (optional)", &format!("{}-auth.json", brand.id), |s| {
            &mut s.settings.quick_add.label
        }))
        .child(labeled(
            t,
            "Auth file JSON",
            TextArea::new(&qa.auth_file_paste)
                .label("Auth file JSON")
                .placeholder("{ \"type\": \"…\", … }")
                .width(None)
                .rows(8)
                .on_edit(|s: &mut AppState| &mut s.settings.quick_add.auth_file_paste)
                .build(&t.k)
                .key("qa-file-json"),
        ))
        .child(
            row().gap(8.0).child(
                Button::new(if qa.busy { "Importing…" } else { "Import Auth File" })
                    .icon(&icons::UPLOAD)
                    .variant(ButtonVariant::Contrast)
                    .disabled(qa.busy)
                    .on_press(import_auth_file)
                    .build(&t.k)
                    .key("qa-file-import"),
            ),
        )
}

fn providers_card(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let list = &s.settings.providers;
    let mut c = card(t, None).key("providers-list").child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text("Configured providers & credentials").font(ty::TITLE).color(p.text))
            .child(badge(t, list.len().to_string(), Tone::Neutral))
            .child(spacer())
            .child(
                Button::new("Refresh")
                    .icon(&icons::REFRESH)
                    .variant(ButtonVariant::Ghost)
                    .disabled(s.settings.loading)
                    .on_press(load_providers)
                    .build(&t.k)
                    .key("providers-refresh"),
            ),
    );
    if list.is_empty() {
        return c.child(empty_state(
            t,
            if s.settings.loading { "Loading providers…" } else { "No providers yet" },
            "Use Quick-Add above: pick a brand, then OAuth, API key or auth file.",
        ));
    }
    for (i, prov) in list.iter().enumerate() {
        let id = prov.id.clone();
        let del_id = prov.id.clone();
        let is_file = matches!(ProviderRef::parse(&prov.id), Some(ProviderRef::File { .. }));
        let mut actions = row().gap(8.0).center_y().child(
            Switch::new(!prov.disabled)
                .label(format!("Enable {}", prov.label))
                .hide_label()
                .on_toggle(move |s: &mut AppState| toggle_provider(s, &id))
                .build(&t.k)
                .key(format!("prov-toggle-{i}")),
        );
        if let Some(ProviderRef::File { name }) = ProviderRef::parse(&prov.id).filter(|_| is_file) {
            actions = actions.child(
                Button::new("Refresh")
                    .variant(ButtonVariant::GhostMuted)
                    .help("Refresh this credential's tokens")
                    .on_press(move |s: &mut AppState| refresh_credential(s, name.clone()))
                    .build(&t.k)
                    .key(format!("prov-refresh-{i}")),
            );
        }
        let confirm_key = format!("provider:{}", prov.id);
        if s.settings.confirm_delete.as_deref() == Some(confirm_key.as_str()) {
            actions = actions
                .child(text(format!("Delete {}?", prov.label)).font(ty::LABEL).color(p.err.fg).nowrap())
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.settings.confirm_delete = None)
                        .build(&t.k)
                        .key(format!("prov-delete-cancel-{i}")),
                )
                .child(
                    Button::new("Delete")
                        .variant(ButtonVariant::Danger)
                        .help(format!("Permanently delete {}", prov.label))
                        .on_press(move |s: &mut AppState| delete_provider(s, &del_id))
                        .build(&t.k)
                        .key(format!("prov-delete-confirm-{i}")),
                );
        } else {
            actions = actions.child(
                Button::new("Delete")
                    .variant(ButtonVariant::Danger)
                    .help(format!("Delete {}", prov.label))
                    .on_press(move |s: &mut AppState| s.settings.confirm_delete = Some(confirm_key.clone()))
                    .build(&t.k)
                    .key(format!("prov-delete-{i}")),
            );
        }
        c = c.child(
            row()
                .key(format!("prov-row-{i}"))
                .w_full()
                .gap(10.0)
                .py(8.0)
                .center_y()
                .border_sides([if i == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0], p.divider)
                .child(badge(t, brand_name(&prov.brand), Tone::Info))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(prov.label.clone()).font(ty::BODY_MEDIUM).color(if prov.disabled { p.text_muted } else { p.text }).truncate())
                        .child(text(prov.detail.clone()).font(ty::SMALL).color(p.text_faint).truncate()),
                )
                .child(badge(t, prov.method.label(), Tone::Neutral))
                .child(badge(t, if prov.disabled { "Disabled" } else { tone_label(prov.status) }, prov.status))
                .child(actions),
        );
    }
    c
}

// --- Proxy keys -----------------------------------------------------------------------------

fn proxy_keys_card(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let st = &s.settings;
    let mut c = card(t, None).key("proxy-keys").child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text("Proxy API keys").font(ty::TITLE).color(p.text))
            .child(badge(t, st.proxy_keys.len().to_string(), Tone::Neutral))
            .child(spacer())
            .child(
                Switch::new(st.reveal_keys)
                    .label("Reveal keys")
                    .on_toggle(|s: &mut AppState| s.settings.reveal_keys ^= true)
                    .build(&t.k)
                    .key("proxy-keys-reveal"),
            ),
    );
    c = c.child(caption(t, "Clients send one of these keys to call this proxy (`Authorization: Bearer <key>`)."));
    if st.proxy_keys.is_empty() {
        c = c.child(empty_state(t, "No proxy keys", "Add a key below so clients can authenticate."));
    }
    for (i, key) in st.proxy_keys.iter().enumerate() {
        let shown = if st.reveal_keys { key.clone() } else { mask_key(key) };
        let copy = key.clone();
        c = c.child(
            row()
                .key(format!("proxy-key-{i}"))
                .w_full()
                .gap(8.0)
                .py(6.0)
                .center_y()
                .border_sides([if i == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0], p.divider)
                .child(text(format!("#{}", i + 1)).font(ty::NUM).color(p.text_faint).w(28.0))
                .child(text(shown).font(ty::MONO).color(p.text).grow(1.0).min_w(0.0).truncate_middle())
                .child(
                    Button::new("Copy")
                        .variant(ButtonVariant::Ghost)
                        .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                            tx.copy(copy.clone());
                            tx.announce("Key copied", rune::LiveRegion::Polite);
                        })
                        .build(&t.k)
                        .key(format!("proxy-key-copy-{i}")),
                )
                .child(proxy_key_delete(s, t, i)),
        );
    }
    c.child(
        row()
            .key("proxy-key-add")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                TextInput::new(&st.new_proxy_key)
                    .label("New proxy key")
                    .placeholder("New key, e.g. sk-team-…")
                    .width(None)
                    .on_edit(|s: &mut AppState| &mut s.settings.new_proxy_key)
                    .on_submit(|s: &mut AppState, _: &mut Tx| add_proxy_key(s))
                    .build(&t.k)
                    .key("proxy-key-new")
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                Button::new("Add key")
                    .icon(&icons::PLUS)
                    .variant(ButtonVariant::Contrast)
                    .on_press(add_proxy_key)
                    .build(&t.k)
                    .key("proxy-key-add-btn"),
            ),
    )
}

/// Delete for proxy key `i`, with an inline confirmation step.
fn proxy_key_delete(s: &AppState, t: &Theme, i: usize) -> El {
    let confirm_key = format!("key:{i}");
    if s.settings.confirm_delete.as_deref() != Some(confirm_key.as_str()) {
        return Button::new("Delete")
            .variant(ButtonVariant::Danger)
            .help("Delete this proxy key")
            .on_press(move |s: &mut AppState| s.settings.confirm_delete = Some(confirm_key.clone()))
            .build(&t.k)
            .key(format!("proxy-key-delete-{i}"));
    }
    row()
        .gap(6.0)
        .center_y()
        .child(text("Delete key?").font(ty::LABEL).color(t.p.err.fg).nowrap())
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.settings.confirm_delete = None)
                .build(&t.k)
                .key(format!("proxy-key-delete-cancel-{i}")),
        )
        .child(
            Button::new("Delete")
                .variant(ButtonVariant::Danger)
                .help("Clients using this key lose access")
                .on_press(move |s: &mut AppState| delete_proxy_key(s, i))
                .build(&t.k)
                .key(format!("proxy-key-delete-confirm-{i}")),
        )
}

fn quick_connect_card(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let base = if s.session.base_url.is_empty() { "http://localhost:8317".to_owned() } else { s.session.base_url.clone() };
    let key = s.settings.proxy_keys.first().cloned();
    let shown_key = match &key {
        Some(k) if s.settings.reveal_keys => k.clone(),
        Some(k) => mask_key(k),
        None => "<proxy-key>".to_owned(),
    };
    let real_key = key.unwrap_or_else(|| "<proxy-key>".to_owned());
    let snippet = |k: &str| {
        format!(
            "export ANTHROPIC_BASE_URL={base}\nexport ANTHROPIC_API_KEY={k}\nexport OPENAI_BASE_URL={base}/v1\nexport OPENAI_API_KEY={k}"
        )
    };
    let shown = snippet(&shown_key);
    let copy = snippet(&real_key);
    let lines: Vec<El> = shown.lines().map(|l| text(l.to_owned()).font(ty::MONO_SMALL).color(p.text).truncate()).collect();
    card(t, Some("Quick connect"))
        .key("quick-connect")
        .child(caption(t, "Point Claude Code, Codex or any OpenAI/Anthropic SDK at this proxy."))
        .child(
            col()
                .key("quick-connect-snippet")
                .w_full()
                .gap(2.0)
                .padding(12.0)
                .radius(metrics::CONTROL_RADIUS)
                .fill(p.raised)
                .border(metrics::BORDER, p.border)
                .children(lines),
        )
        .child(
            row().gap(8.0).child(
                Button::new("Copy snippet")
                    .variant(ButtonVariant::Outline)
                    .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                        tx.copy(copy.clone());
                        tx.announce("Snippet copied", rune::LiveRegion::Polite);
                    })
                    .build(&t.k)
                    .key("quick-connect-copy"),
            ),
        )
}

// --- Proxy config ---------------------------------------------------------------------------

fn config_card(s: &AppState, t: &Theme) -> El {
    let st = &s.settings;
    let mode = SegmentedControl::new(&["Structured", "Raw YAML"], Some(usize::from(st.config_raw_mode)))
        .fit()
        .label("Config editor mode")
        .on_pick(|s: &mut AppState, i, _: &mut Tx| s.settings.config_raw_mode = i == 1)
        .build(&t.k)
        .key("config-mode");
    let header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("Runtime config").font(ty::TITLE).color(t.p.text))
        .child(match &st.config_etag {
            Some(_) => badge(t, "ETag tracked", Tone::Neutral),
            None => badge(t, "No ETag", Tone::Warn),
        })
        .child(spacer())
        .child(mode)
        .child(
            Button::new("Reload")
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Ghost)
                .disabled(st.loading)
                .on_press(load_config)
                .build(&t.k)
                .key("config-reload"),
        );
    let c = card(t, None).key("config-card").child(header);
    if st.config_raw_mode { c.child(yaml_editor(s, t)) } else { c.child(structured_config(s, t)) }
}

fn structured_config(s: &AppState, t: &Theme) -> El {
    let st = &s.settings;
    let switch = |key: &str, label: &str, desc: &str, on: bool, f: fn(&mut AppState)| {
        Switch::new(on).label(label).description(desc).on_toggle(f).build(&t.k).key(key.to_owned())
    };
    let switches = col()
        .key("config-switches")
        .w_full()
        .auto_fit_columns(260.0)
        .gap(14.0)
        .child(switch("cfg-debug", "Debug", "Verbose server logging", st.debug, |s| s.settings.debug ^= true))
        .child(switch("cfg-request-log", "Request logging", "Keep request/response logs", st.request_log, |s| {
            s.settings.request_log ^= true
        }))
        .child(switch("cfg-log-file", "Log to file", "Write logs to disk", st.logging_to_file, |s| {
            s.settings.logging_to_file ^= true
        }))
        .child(switch("cfg-ws-auth", "WebSocket auth", "Require auth on /v1/ws", st.ws_auth, |s| s.settings.ws_auth ^= true))
        .child(switch(
            "cfg-force-prefix",
            "Force model prefix",
            "Unprefixed models only use unprefixed credentials",
            st.force_model_prefix,
            |s| s.settings.force_model_prefix ^= true,
        ));
    let retry = row()
        .key("cfg-retry")
        .gap(8.0)
        .center_y()
        .child(
            col()
                .gap(2.0)
                .child(text("Request retry rounds").font(ty::LABEL).color(t.p.text))
                .child(caption(t, "Extra credential rounds after a 403/408/429/5xx")),
        )
        .child(spacer())
        .child(
            Button::new("−")
                .variant(ButtonVariant::Neutral)
                .help("Fewer retry rounds")
                .disabled(st.request_retry == 0)
                .on_press(|s: &mut AppState| s.settings.request_retry = s.settings.request_retry.saturating_sub(1))
                .build(&t.k)
                .key("cfg-retry-dec"),
        )
        .child(
            text(st.request_retry.to_string())
                .font(ty::NUM)
                .color(t.p.text)
                .w(32.0)
                .align(rune::Align::Center)
                .label(format!("{} retry rounds", st.request_retry)),
        )
        .child(
            Button::new("+")
                .variant(ButtonVariant::Neutral)
                .help("More retry rounds")
                .disabled(st.request_retry >= 99)
                .on_press(|s: &mut AppState| s.settings.request_retry = (s.settings.request_retry + 1).min(99))
                .build(&t.k)
                .key("cfg-retry-inc"),
        );
    col()
        .key("config-structured")
        .w_full()
        .gap(16.0)
        .child(switches)
        .child(retry)
        .child(input(t, "cfg-proxy-url", &st.proxy_url, "Upstream proxy URL", "socks5://proxy:1080 (empty = environment)", |s| {
            &mut s.settings.proxy_url
        }))
        .child(
            row().gap(8.0).child(
                Button::new(if st.loading { "Saving…" } else { "Save Config" })
                    .variant(ButtonVariant::Contrast)
                    .disabled(st.loading || !st.config_loaded)
                    .help(if st.config_loaded { "Save these settings" } else { "Waiting for the server config to load" })
                    .on_press(save_structured_config)
                    .build(&t.k)
                    .key("cfg-save"),
            ),
        )
}

fn yaml_editor(s: &AppState, t: &Theme) -> El {
    let st = &s.settings;
    let dirty = st.config_dirty();
    col()
        .key("config-yaml")
        .w_full()
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(caption(t, "config.yaml as stored on the server (comments preserved). Saves are guarded by If-Match."))
                .child(spacer())
                .child(if dirty { badge(t, "Unsaved changes", Tone::Warn) } else { badge(t, "Saved", Tone::Ok) }),
        )
        .child(
            TextArea::new(&st.config_yaml)
                .label("config.yaml")
                .placeholder("# config.yaml")
                .width(None)
                .rows(24)
                .spellcheck(false)
                .on_edit(|s: &mut AppState| &mut s.settings.config_yaml)
                .build(&t.k)
                .key("config-yaml-editor"),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if st.loading { "Saving…" } else { "Save YAML" })
                        .variant(ButtonVariant::Contrast)
                        .disabled(!dirty || st.loading || !st.config_loaded)
                        .on_press(save_yaml)
                        .build(&t.k)
                        .key("config-yaml-save"),
                )
                .child(
                    Button::new("Discard changes")
                        .variant(ButtonVariant::Ghost)
                        .disabled(!dirty)
                        .on_press(|s: &mut AppState| {
                            let saved = s.settings.config_saved.clone();
                            s.settings.config_yaml = rune::TextEdit::new(&saved);
                        })
                        .build(&t.k)
                        .key("config-yaml-discard"),
                ),
        )
}

// --- Models ---------------------------------------------------------------------------------

fn models_card(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let st = &s.settings;
    let needle = st.model_filter.text.trim().to_lowercase();
    let mut groups: BTreeMap<String, Vec<&ModelEntry>> = BTreeMap::new();
    for m in st.models.iter().filter(|m| {
        needle.is_empty()
            || m.id.to_lowercase().contains(&needle)
            || m.provider.to_lowercase().contains(&needle)
            || m.owned_by.to_lowercase().contains(&needle)
    }) {
        groups.entry(m.provider.clone()).or_default().push(m);
    }
    let shown: usize = groups.values().map(Vec::len).sum();
    let toolbar = row()
        .key("models-toolbar")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            TextInput::new(&st.model_filter)
                .label("Filter models")
                .placeholder("Filter by model or provider…")
                .leading_icon(&icons::SEARCH)
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.settings.model_filter)
                .build(&t.k)
                .key("models-filter")
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            Button::new("Refresh /v1/models")
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Neutral)
                .disabled(st.loading)
                .on_press(load_models)
                .build(&t.k)
                .key("models-refresh"),
        )
        .child(
            Button::new("Sync Global Catalog")
                .variant(ButtonVariant::Outline)
                .disabled(st.loading)
                .help("Refresh the backend's global model catalogs (not credentials)")
                .on_press(sync_catalog)
                .build(&t.k)
                .key("models-sync"),
        );
    let mut c = card(t, None)
        .key("models-card")
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(text("Models catalog").font(ty::TITLE).color(p.text))
                .child(badge(t, format!("{shown} / {}", st.models.len()), Tone::Neutral)),
        )
        .child(caption(t, "The public /v1/models list, fetched with the first proxy key."))
        .child(toolbar);
    if groups.is_empty() {
        return c.child(empty_state(
            t,
            if st.loading { "Loading models…" } else if st.models.is_empty() { "No models loaded" } else { "No matches" },
            "Refresh /v1/models to list what clients can request.",
        ));
    }
    for (provider, models) in groups {
        let chips: Vec<El> = models
            .iter()
            .map(|m| {
                el().h(24.0)
                    .px(8.0)
                    .center()
                    .radius(6.0)
                    .fill(p.raised)
                    .border(metrics::BORDER, p.border)
                    .child(text(m.id.clone()).font(ty::MONO_SMALL).color(p.text).nowrap())
            })
            .collect();
        c = c.child(
            col()
                .key(format!("models-group-{provider}"))
                .w_full()
                .gap(8.0)
                .pt(4.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(text(provider.clone()).font(ty::BODY_MEDIUM).color(p.text))
                        .child(badge(t, models.len().to_string(), Tone::Info)),
                )
                .child(row().w_full().flex_wrap().gap(6.0).children(chips)),
        );
    }
    c
}

// --- Plugins --------------------------------------------------------------------------------

fn plugins_card(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let st = &s.settings;
    let mut c = card(t, None).key("plugins-card").child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text("Plugins").font(ty::TITLE).color(p.text))
            .child(badge(t, st.plugins.len().to_string(), Tone::Neutral))
            .child(spacer())
            .child(
                Button::new("Refresh")
                    .icon(&icons::REFRESH)
                    .variant(ButtonVariant::Ghost)
                    .disabled(st.loading)
                    .on_press(load_plugins)
                    .build(&t.k)
                    .key("plugins-refresh"),
            ),
    );
    if st.plugins.is_empty() {
        return c.child(empty_state(
            t,
            if st.loading { "Loading plugins…" } else { "No plugins" },
            "Installed plugins and whether the backend registered them appear here.",
        ));
    }
    for (i, plugin) in st.plugins.iter().enumerate() {
        let id = plugin.id.clone();
        let enabled = plugin.enabled;
        c = c.child(
            row()
                .key(format!("plugin-row-{i}"))
                .w_full()
                .gap(10.0)
                .py(8.0)
                .center_y()
                .border_sides([if i == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0], p.divider)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(plugin.name.clone()).font(ty::BODY_MEDIUM).color(p.text).truncate())
                        .child(text(plugin.id.clone()).font(ty::MONO_SMALL).color(p.text_faint).truncate()),
                )
                .child(badge(t, if plugin.version.is_empty() { "v—".to_owned() } else { format!("v{}", plugin.version.trim_start_matches('v')) }, Tone::Neutral))
                .child(if plugin.trusted { badge(t, "Registered", Tone::Ok) } else { badge(t, "Not loaded", Tone::Warn) })
                .child(
                    Switch::new(enabled)
                        .label(format!("Enable {}", plugin.name))
                        .hide_label()
                        .on_toggle(move |s: &mut AppState| toggle_plugin(s, id.clone(), !enabled))
                        .build(&t.k)
                        .key(format!("plugin-toggle-{i}")),
                ),
        );
    }
    c
}

// --- Export / Import ------------------------------------------------------------------------

fn export_card(s: &AppState, t: &Theme) -> El {
    let b = &s.settings.backup;
    let mut c = card(t, Some("Export workspace bundle"))
        .key("backup-export")
        .child(caption(t, "Config, routing and providers in one JSON file. Secrets are redacted unless you include them."))
        .child(
            Switch::new(b.include_secrets)
                .label("Include secrets")
                .description("API keys, tokens and passwords are exported in plain text")
                .on_toggle(|s: &mut AppState| s.settings.backup.include_secrets ^= true)
                .build(&t.k)
                .key("backup-include-secrets"),
        )
        .child(
            row().gap(8.0).child(
                Button::new(if b.exporting { "Exporting…" } else { "Export Bundle JSON" })
                    .icon(&icons::DOWNLOAD)
                    .variant(ButtonVariant::Contrast)
                    .disabled(b.exporting)
                    .on_press(export_bundle)
                    .build(&t.k)
                    .key("backup-export-btn"),
            ),
        );
    if b.include_secrets {
        c = c.child(badge(t, "Secrets will be included", Tone::Warn));
    }
    if let Some(last) = &b.last_export {
        c = c.child(ok_banner(t, "backup-last-export", last));
    }
    c
}

fn import_card(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let b = &s.settings.backup;
    let mut c = card(t, Some("Import bundle (dry run)"))
        .key("backup-import")
        .child(caption(t, "Paste a workspace bundle to preview what would change. Nothing is written to the server."))
        .child(
            TextArea::new(&b.import_input)
                .label("Workspace bundle JSON")
                .placeholder("{ \"format\": \"cpamc_workspace_bundle_v1\", … }")
                .width(None)
                .rows(8)
                .spellcheck(false)
                .on_edit(|s: &mut AppState| &mut s.settings.backup.import_input)
                .build(&t.k)
                .key("backup-import-json"),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if b.importing { "Comparing…" } else { "Preview Import Diff" })
                        .icon(&icons::UPLOAD)
                        .variant(ButtonVariant::Contrast)
                        .disabled(b.importing)
                        .on_press(preview_import)
                        .build(&t.k)
                        .key("backup-preview-btn"),
                )
                .child(
                    Button::new("Clear")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| {
                            let b = &mut s.settings.backup;
                            b.import_input = rune::TextEdit::new("");
                            b.import_preview = None;
                            b.diff_lines.clear();
                            b.error = None;
                        })
                        .build(&t.k)
                        .key("backup-clear"),
                ),
        );
    if let Some(err) = &b.error {
        c = c.child(error_banner(t, "backup-error", err));
    }
    if let Some(summary) = &b.import_preview {
        c = c.child(text(summary.clone()).font(ty::SMALL).color(p.text).wrap().key("backup-summary"));
    }
    if !b.diff_lines.is_empty() {
        let lines: Vec<El> = b
            .diff_lines
            .iter()
            .map(|line| {
                let color = match line.chars().next() {
                    Some('+') => p.ok.fg,
                    Some('-') => p.err.fg,
                    Some('~') => p.info.fg,
                    Some('!') => p.warn.fg,
                    _ => p.text_muted,
                };
                text(line.clone()).font(ty::MONO_SMALL).color(color).wrap()
            })
            .collect();
        c = c.child(
            col()
                .key("backup-diff")
                .w_full()
                .gap(3.0)
                .padding(12.0)
                .radius(metrics::CONTROL_RADIUS)
                .fill(p.raised)
                .border(metrics::BORDER, p.border)
                .children(lines),
        );
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_refs_round_trip() {
        for r in [
            ProviderRef::Group { family: "openai-compatibility".into(), index: 3, name: "team:a".into() },
            ProviderRef::Group { family: "claude".into(), index: 0, name: String::new() },
            ProviderRef::File { name: "codex-me@example.com.json".into() },
        ] {
            assert_eq!(ProviderRef::parse(&r.encode()), Some(r));
        }
        assert_eq!(ProviderRef::parse("nope"), None);
    }

    #[test]
    fn brands_cover_curated_and_descriptor_brands() {
        let brands = all_brands();
        assert_eq!(brands[0].id, BRANDS[0].id);
        for d in PROVIDER_DESCRIPTORS {
            assert!(brands.iter().any(|b| b.id == d.id.id()), "{:?}", d.id);
        }
        assert_eq!(family_for("claude"), Some("claude"));
        assert_eq!(family_for("kimi"), Some("openai-compatibility"));
        assert_eq!(family_for("copilot"), None);
    }

    #[test]
    fn plugins_tab_is_gated() {
        let mut s = AppState::default();
        assert!(!visible_tabs(&s).contains(&SettingsTab::Plugins));
        s.session.plugins_supported = true;
        assert!(visible_tabs(&s).contains(&SettingsTab::Plugins));
    }

    #[test]
    fn api_key_form_validates_and_builds_group() {
        let mut s = AppState::default();
        pick_brand(&mut s, "codex");
        assert_eq!(s.settings.quick_add.method, AuthMethod::OAuth);
        s.settings.quick_add.method = AuthMethod::ApiKey;
        assert!(api_key_entry(&s).is_err(), "empty key");
        s.settings.quick_add.api_key = rune::TextEdit::new("sk-test");
        assert!(api_key_entry(&s).unwrap_err().contains("base URL"), "codex requires a base URL");
        s.settings.quick_add.base_url = rune::TextEdit::new("https://api.example.com/v1");
        s.settings.quick_add.websockets = true;
        let (entry, _) = api_key_entry(&s).expect("valid");
        assert_eq!(entry.family, "codex");
        assert_eq!(entry.keys[0].api_key, "sk-test");
        assert_eq!(entry.keys[0].extra.get("websockets"), Some(&json!(true)));
        assert_eq!(entry.priority, Some(1));
    }

    #[test]
    fn sponsor_and_meta_brands_never_send_an_empty_base_url() {
        let mut s = AppState::default();
        for (id, url) in [
            ("kimi", "https://api.moonshot.ai/v1"),
            ("apikeyFun", "https://api.apikey.fan/v1"),
            ("fennoAI", "https://api.fenno.ai/v1"),
            ("qiniuCloud", "https://api.qnaigc.com/v1"),
            ("aiCodeMirror", "https://api.aicodemirror.ai/v1"),
        ] {
            pick_brand(&mut s, id);
            s.settings.quick_add.method = AuthMethod::ApiKey;
            s.settings.quick_add.api_key = rune::TextEdit::new("sk-test");
            s.settings.quick_add.base_url = rune::TextEdit::new("");
            let (entry, _) = api_key_entry(&s).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(entry.family, "openai-compatibility", "{id}");
            assert_eq!(entry.base_url.as_deref(), Some(url), "{id} falls back to its preset");
            assert_eq!(entry.name, id, "{id} is named after its brand");
        }
        // A typed endpoint wins over the preset.
        s.settings.quick_add.base_url = rune::TextEdit::new("https://api.claudecode.net.cn/v1");
        assert_eq!(api_key_entry(&s).unwrap().0.base_url.as_deref(), Some("https://api.claudecode.net.cn/v1"));

        // Meta: optional base URL (the backend default applies), no name field.
        pick_brand(&mut s, "meta");
        s.settings.quick_add.method = AuthMethod::ApiKey;
        s.settings.quick_add.base_url = rune::TextEdit::new("");
        s.settings.quick_add.label = rune::TextEdit::new("ignored");
        let (entry, d) = api_key_entry(&s).expect("meta");
        assert!(!d.supports_name);
        assert_eq!(entry.name, "", "the name input is hidden, so it is not sent");
        assert_eq!(entry.base_url, None);
        assert_eq!(default_base_url(&entry.family), Some("https://api.meta.ai/v1"));

        // Plain OpenAI-compatible still requires an endpoint.
        pick_brand(&mut s, "openaiCompatibility");
        s.settings.quick_add.base_url = rune::TextEdit::new("");
        assert!(api_key_entry(&s).unwrap_err().contains("base URL"));
    }

    #[test]
    fn hidden_plugins_tab_normalizes_and_tab_loads_bump_request_id() {
        let mut s = AppState::default();
        s.session.status = crate::state::ConnStatus::Connected;
        s.handle = None;
        s.session.plugins_supported = false;
        s.route = Route::Settings(SettingsTab::Plugins);
        s.settings.tab = SettingsTab::Plugins;
        s.settings.loading = true;
        s.settings.confirm_delete = Some("key:0".into());
        let before = s.settings.request_id;
        load_settings_tab(&mut s);
        assert_eq!(s.settings.tab, SettingsTab::Providers);
        assert_eq!(s.route, Route::Settings(SettingsTab::Providers));
        assert_eq!(s.settings.request_id, before + 1, "older tab answers are now stale");
        assert!(!s.settings.loading, "no stuck spinner from a superseded load");
        assert_eq!(s.settings.confirm_delete, None);
    }

    #[test]
    fn config_cannot_be_saved_before_it_loads() {
        let mut s = AppState::default();
        assert!(!s.settings.config_loaded);
        save_structured_config(&mut s);
        assert!(s.settings.error.as_deref().is_some_and(|e| e.contains("Load the server config")));
        s.settings.error = None;
        s.settings.config_yaml = rune::TextEdit::new("debug: true\n");
        save_yaml(&mut s);
        assert!(s.settings.error.is_some());
    }

    #[test]
    fn switching_brand_abandons_the_oauth_flow() {
        let mut s = AppState::default();
        pick_brand(&mut s, "claude");
        let flow = oauth_flow();
        s.settings.quick_add.oauth_state = Some("st".into());
        pick_brand(&mut s, "codex");
        assert_ne!(oauth_flow(), flow);
        assert_eq!(s.settings.quick_add.oauth_state, None);
        assert!(!s.settings.quick_add.busy);
    }

    #[test]
    fn deletes_confirm_inline_and_quick_add_collapses() {
        use rune::Env;
        let mut rt = crate::app().headless_runtime(crate::WINDOW_SIZE, Env { system_dark: true, scale: 1.0 });
        rt.update(|s, _| {
            s.handle = None; // hermetic: no network
            s.session.status = crate::state::ConnStatus::Connected;
            s.navigate(Route::Settings(SettingsTab::Providers));
            s.settings.providers.push(group_summary(&ProviderEntry {
                family: "claude".into(),
                name: "c1".into(),
                ..Default::default()
            }));
            s.settings.quick_add.open = false;
            s.settings.quick_add.api_key = rune::TextEdit::new("draft-key");
        });
        rt.frame(0.0);
        // Configured providers exist: Quick-Add starts collapsed.
        assert!(rt.find("qa-toggle").is_some());
        assert!(rt.find("qa-brands").is_none());
        // Toolbar "Add provider" opens it without wiping the draft.
        let (x, y) = rt.find("settings-add-provider").expect("add provider");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.settings.quick_add.open);
        assert_eq!(rt.state.settings.quick_add.api_key.text, "draft-key");
        assert!(rt.find("qa-brands").is_some());

        // Delete asks first.
        let (x, y) = rt.find("prov-delete-0").expect("delete");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.settings.confirm_delete.as_deref().is_some_and(|c| c.starts_with("provider:")));
        assert!(rt.find("prov-delete-confirm-0").is_some());
        let (x, y) = rt.find("prov-delete-cancel-0").expect("cancel");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.settings.confirm_delete, None);
        assert_eq!(rt.state.settings.providers.len(), 1, "nothing deleted");
    }

    #[test]
    fn config_fields_read_v8_paths() {
        let mut s = AppState::default();
        let doc = json!({
            "observability": { "logs": { "debug": true, "request-log": false, "logging-to-file": true } },
            "routing": { "force-model-prefix": true, "retry": { "request-retry": 5 } },
            "requests": { "proxy-url": "socks5://p:1" },
        });
        apply_config_fields(&mut s, &doc);
        assert!(s.settings.debug && s.settings.logging_to_file && s.settings.force_model_prefix);
        assert!(!s.settings.request_log);
        assert!(s.settings.ws_auth, "ws-auth defaults to true");
        assert_eq!(s.settings.request_retry, 5);
        assert_eq!(s.settings.proxy_url.text, "socks5://p:1");
        let patch = config_patch(&s);
        assert_eq!(patch["routing"]["retry"]["request-retry"], json!(5));
        assert_eq!(patch["requests"]["proxy-url"], json!("socks5://p:1"));
    }

    #[test]
    fn keys_are_masked() {
        assert_eq!(mask_key("sk-1234567890"), "sk-1••••••7890");
        assert_eq!(mask_key("abc"), "••••");
    }

    #[test]
    fn every_tab_renders() {
        let t = Theme::new(crate::theme::ThemeMode::Dark, true);
        let mut s = AppState::default();
        s.session.plugins_supported = true;
        s.settings.providers.push(group_summary(&ProviderEntry { family: "claude".into(), name: "c1".into(), ..Default::default() }));
        s.settings.proxy_keys.push("sk-1234567890".into());
        s.settings.models.push(ModelEntry { id: "claude-x".into(), owned_by: "anthropic".into(), provider: "anthropic".into() });
        s.settings.plugins.push(PluginInfo { id: "p".into(), name: "P".into(), version: "1.0".into(), enabled: true, trusted: true });
        s.settings.backup.diff_lines = vec!["+ provider claude:c1".into(), "! warning".into()];
        for tab in SettingsTab::ALL {
            s.settings.tab = tab;
            for method in AuthMethod::ALL {
                s.settings.quick_add.method = method;
                let _ = sub_nav(&s, &t, tab);
                let _ = match tab {
                    SettingsTab::Providers => quick_add_card(&s, &t).child(providers_card(&s, &t)),
                    SettingsTab::ProxyKeys => proxy_keys_card(&s, &t).child(quick_connect_card(&s, &t)),
                    SettingsTab::ProxyConfig => config_card(&s, &t),
                    SettingsTab::ModelsCatalog => models_card(&s, &t),
                    SettingsTab::Plugins => plugins_card(&s, &t),
                    SettingsTab::Backup => export_card(&s, &t).child(import_card(&s, &t)),
                };
            }
        }
        s.settings.config_raw_mode = true;
        let _ = config_card(&s, &t);
    }
}
