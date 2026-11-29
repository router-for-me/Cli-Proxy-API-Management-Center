//! Application state for the Rune UI: the route, the session (with its connection revision
//! guard), one state struct per view, overlays (About popover, ⌘K palette, toasts) and the web
//! hash-routing helper.
//!
//! State types here are UI-shaped and independent of `crate::api`: Wave 2 views map the API
//! layer's normalized types into them (or store API types alongside) so views stay buildable and
//! testable without a backend. Handlers mutate state; `view` functions only read it.

use std::collections::VecDeque;

use rune::{AppHandle, TextEdit};

use crate::api::http::ApiClient;
use crate::api::types::ErrorLogFile;
use crate::theme::{ThemeMode, Tone};

/// Spawns an async task on the current platform (wasm32 browser microtask or native tokio thread).
#[cfg(target_arch = "wasm32")]
pub fn spawn_task<F>(fut: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    wasm_bindgen_futures::spawn_local(fut);
}

/// Spawns an async task on the current platform (native background tokio runtime).
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_task<F>(fut: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    let rt = RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    });
    rt.spawn(fut);
}

// ---------------------------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------------------------

/// Tabs of the unified Settings view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    #[default]
    Providers,
    ProxyKeys,
    ProxyConfig,
    ModelsCatalog,
    Plugins,
    /// Export / Import bundle.
    Backup,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 6] = [
        SettingsTab::Providers,
        SettingsTab::ProxyKeys,
        SettingsTab::ProxyConfig,
        SettingsTab::ModelsCatalog,
        SettingsTab::Plugins,
        SettingsTab::Backup,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            SettingsTab::Providers => "providers",
            SettingsTab::ProxyKeys => "proxy-keys",
            SettingsTab::ProxyConfig => "proxy-config",
            SettingsTab::ModelsCatalog => "models",
            SettingsTab::Plugins => "plugins",
            SettingsTab::Backup => "backup",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            SettingsTab::Providers => "Providers",
            SettingsTab::ProxyKeys => "Proxy keys",
            SettingsTab::ProxyConfig => "Proxy config",
            SettingsTab::ModelsCatalog => "Models",
            SettingsTab::Plugins => "Plugins",
            SettingsTab::Backup => "Export / Import",
        }
    }

    pub fn from_slug(slug: &str) -> Option<SettingsTab> {
        SettingsTab::ALL.into_iter().find(|t| t.slug() == slug)
    }

    pub fn index(self) -> usize {
        SettingsTab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// A top-level destination. The four operational views plus Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Route {
    #[default]
    Usage,
    Traffic,
    Quotas,
    Routing,
    Settings(SettingsTab),
}

impl Route {
    /// The rail's `PROXY DATA` section, in order.
    pub const PRIMARY: [Route; 4] = [Route::Usage, Route::Traffic, Route::Quotas, Route::Routing];

    pub fn slug(self) -> &'static str {
        match self {
            Route::Usage => "usage",
            Route::Traffic => "traffic",
            Route::Quotas => "quotas",
            Route::Routing => "routing",
            Route::Settings(_) => "settings",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Route::Usage => "Usage",
            Route::Traffic => "Traffic",
            Route::Quotas => "Quotas",
            Route::Routing => "Routing",
            Route::Settings(_) => "Settings",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Route::Usage => "Tokens, cost and requests across clients, providers and models",
            Route::Traffic => "Live request log with status, latency and token detail",
            Route::Quotas => "Credential quota windows, headroom and reset timeline",
            Route::Routing => "Strategy, credential pools, model aliases and exclusions",
            Route::Settings(_) => "Providers, keys, runtime config, models, plugins and backups",
        }
    }

    pub fn is_settings(self) -> bool {
        matches!(self, Route::Settings(_))
    }

    /// `#/usage`, `#/settings/proxy-keys`, …
    pub fn to_hash(self) -> String {
        match self {
            Route::Settings(tab) => format!("#/settings/{}", tab.slug()),
            other => format!("#/{}", other.slug()),
        }
    }

    /// Parses `#/traffic`, `/traffic`, `traffic`, `#/settings/plugins`. Unknown paths are `None`.
    pub fn from_hash(hash: &str) -> Option<Route> {
        let path = hash.trim_start_matches('#').trim_start_matches('/');
        let path = path.split(['?', '&']).next().unwrap_or("");
        let mut parts = path.split('/').filter(|p| !p.is_empty());
        let head = parts.next().unwrap_or("usage");
        Some(match head {
            "usage" | "dashboard" => Route::Usage,
            "traffic" | "logs" => Route::Traffic,
            "quotas" | "quota" => Route::Quotas,
            "routing" => Route::Routing,
            "settings" => Route::Settings(parts.next().and_then(SettingsTab::from_slug).unwrap_or_default()),
            // Legacy React routes land on their Settings tab.
            "providers" | "ai-providers" | "auth-files" | "oauth" => Route::Settings(SettingsTab::Providers),
            "config" => Route::Settings(SettingsTab::ProxyConfig),
            "plugins" => Route::Settings(SettingsTab::Plugins),
            _ => return None,
        })
    }
}

/// Web hash routing. No-ops natively, where the route lives only in state.
pub mod hash {
    use super::Route;

    /// The route in `location.hash`, if it names one.
    pub fn read() -> Option<Route> {
        #[cfg(target_arch = "wasm32")]
        {
            let hash = web_sys::window()?.location().hash().ok()?;
            Route::from_hash(&hash)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            None
        }
    }

    /// Writes `route` to `location.hash` (adds a history entry, so Back works) unless it is
    /// already there.
    pub fn write(route: Route) {
        #[cfg(target_arch = "wasm32")]
        if let Some(window) = web_sys::window() {
            let next = route.to_hash();
            let location = window.location();
            if location.hash().ok().as_deref() != Some(next.as_str()) {
                let _ = location.set_hash(&next);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = route;
    }
}

// ---------------------------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConnStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

/// The login form. `TextEdit` holds caret and selection, so form fields live in state.
#[derive(Clone)]
pub struct LoginForm {
    pub base_url: TextEdit,
    pub management_key: TextEdit,
    pub remember: bool,
    pub reveal_key: bool,
    pub error: Option<String>,
}

impl Default for LoginForm {
    fn default() -> Self {
        Self {
            base_url: TextEdit::new(default_base_url()),
            management_key: TextEdit::new(""),
            remember: true,
            reveal_key: false,
            error: None,
        }
    }
}

/// The origin the page was served from (the backend hosts `management.html`), else localhost.
pub fn default_base_url() -> String {
    #[cfg(target_arch = "wasm32")]
    if let Some(origin) = web_sys::window().and_then(|w| w.location().origin().ok())
        && origin.starts_with("http")
    {
        return origin;
    }
    "http://localhost:8317".to_owned()
}

/// Who we're connected to. `revision` increases on every connect, disconnect and connection
/// switch: async work captures it and drops its answer when it no longer matches
/// ([`Session::is_current`]), so an old server's response never lands in a new session.
#[derive(Clone, Default)]
pub struct Session {
    pub status: ConnStatus,
    pub revision: u64,
    pub base_url: String,
    /// Held in memory only; persistence follows `LoginForm::remember` (see `crate::api`).
    pub management_key: String,
    pub server_version: Option<String>,
    pub server_build_date: Option<String>,
    /// Backend advertises plugin support (`server-plugin-support-update` in the React client).
    /// Plugin routes and the Plugins settings tab stay hidden while false.
    pub plugins_supported: bool,
    pub login: LoginForm,
    /// Shared Management API client pinned to this session's connection revision.
    pub client: ApiClient,
}

impl Session {
    pub fn connected(&self) -> bool {
        self.status == ConnStatus::Connected
    }

    pub fn is_current(&self, revision: u64) -> bool {
        self.revision == revision
    }

    /// Starts a connection attempt from the login form; returns the revision the attempt must
    /// present to [`AppState::finish_connect`].
    pub fn begin_connect(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1);
        // Same normalization as the API client: trims, drops a pasted `/v8/management` suffix and
        // defaults the scheme, so the About popover, saved session and errors show the real host.
        self.base_url = crate::api::http::normalize_api_base(&self.login.base_url.text);
        self.management_key = self.login.management_key.text.trim().to_owned();
        self.client.set_config(&self.base_url, &self.management_key, None);
        self.login.error = None;
        self.status = ConnStatus::Connecting;
        self.revision
    }

    /// Forgets the server and key, and invalidates in-flight requests. The login form's key is
    /// cleared too, so signing out (or a 401) never leaves the old key pre-filled.
    pub fn disconnect(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.status = ConnStatus::Disconnected;
        self.management_key.clear();
        self.login.management_key.clear();
        self.login.reveal_key = false;
        self.client.clear();
        self.server_version = None;
        self.server_build_date = None;
        self.plugins_supported = false;
    }

    /// `v8.4` style label for the rail's status pill.
    pub fn version_label(&self) -> String {
        match &self.server_version {
            Some(v) => {
                let v = v.trim_start_matches('v');
                let short: Vec<&str> = v.split('.').take(2).collect();
                format!("v{}", short.join("."))
            }
            None => "v—".to_owned(),
        }
    }
}

/// What a connection attempt found (filled by the API layer).
#[derive(Clone, Debug, Default)]
pub struct ConnectInfo {
    pub server_version: Option<String>,
    pub server_build_date: Option<String>,
    pub plugins_supported: bool,
}

// ---------------------------------------------------------------------------------------------
// Usage
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UsageRange {
    #[default]
    H24,
    D7,
    D30,
    D90,
}

impl UsageRange {
    pub const ALL: [UsageRange; 4] = [UsageRange::H24, UsageRange::D7, UsageRange::D30, UsageRange::D90];
    pub fn label(self) -> &'static str {
        match self {
            UsageRange::H24 => "24h",
            UsageRange::D7 => "7d",
            UsageRange::D30 => "30d",
            UsageRange::D90 => "90d",
        }
    }
    pub fn hours(self) -> u32 {
        match self {
            UsageRange::H24 => 24,
            UsageRange::D7 => 24 * 7,
            UsageRange::D30 => 24 * 30,
            UsageRange::D90 => 24 * 90,
        }
    }
    pub fn index(self) -> usize {
        UsageRange::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GroupBy {
    Client,
    Provider,
    #[default]
    Model,
    Account,
}

impl GroupBy {
    pub const ALL: [GroupBy; 4] = [GroupBy::Client, GroupBy::Provider, GroupBy::Model, GroupBy::Account];
    pub fn label(self) -> &'static str {
        match self {
            GroupBy::Client => "Client",
            GroupBy::Provider => "Provider",
            GroupBy::Model => "Model",
            GroupBy::Account => "Account",
        }
    }
    pub fn index(self) -> usize {
        GroupBy::ALL.iter().position(|g| *g == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MetricMode {
    #[default]
    TokensCost,
    /// Latency percentiles; shown as "coming soon" until the backend reports them.
    LatencyFuture,
}

/// One time bucket of the usage chart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsagePoint {
    /// Bucket start, Unix seconds.
    pub ts: i64,
    pub cache_read: u64,
    pub input: u64,
    pub output: u64,
    pub requests: u64,
    pub cost: f64,
}

/// One row of the group-by breakdown table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageRow {
    pub key: String,
    pub label: String,
    pub top_model: Option<String>,
    pub requests: u64,
    pub cache_read: u64,
    pub input: u64,
    pub output: u64,
    pub cost: f64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageTotals {
    pub requests: u64,
    pub failed: u64,
    pub sessions: u64,
    pub cache_read: u64,
    pub input: u64,
    pub output: u64,
    pub cost: f64,
    pub cache_savings: f64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
}

/// A usage export loaded from a file, overlaid on (or replacing) live data.
#[derive(Clone, Debug, Default)]
pub struct ImportedSnapshot {
    pub name: String,
    pub imported_at: i64,
    pub series: Vec<UsagePoint>,
    pub rows: Vec<UsageRow>,
    pub totals: UsageTotals,
}

#[derive(Clone)]
pub struct UsageState {
    pub range: UsageRange,
    pub group_by: GroupBy,
    pub metric: MetricMode,
    pub loading: bool,
    pub error: Option<String>,
    pub updated_at: Option<i64>,
    pub series: Vec<UsagePoint>,
    pub series_p50_ms: Vec<f64>,
    pub series_p95_ms: Vec<f64>,
    pub rows: Vec<UsageRow>,
    pub totals: UsageTotals,
    pub imported: Option<ImportedSnapshot>,
    /// Draw the imported snapshot over live data (otherwise it replaces it).
    pub overlay_imported: bool,
    /// The Export / Import tray under the toolbar.
    pub tray_open: bool,
    /// JSON snapshot paste area for offline import.
    pub import_input: TextEdit,
    /// Hovered chart bucket, for the crosshair tooltip.
    pub hover_bucket: Option<usize>,
    /// Monotonic request counter guarding against ABA responses.
    pub request_id: u64,
}

impl Default for UsageState {
    fn default() -> Self {
        Self {
            range: UsageRange::D7,
            group_by: GroupBy::Client,
            metric: MetricMode::TokensCost,
            loading: false,
            error: None,
            updated_at: None,
            series: Vec::new(),
            series_p50_ms: Vec::new(),
            series_p95_ms: Vec::new(),
            rows: Vec::new(),
            totals: UsageTotals::default(),
            imported: None,
            overlay_imported: true,
            tray_open: false,
            import_input: TextEdit::new(""),
            hover_bucket: None,
            request_id: 0,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Traffic
// ---------------------------------------------------------------------------------------------

/// A fixed-capacity FIFO: pushing past capacity drops the oldest entry.
#[derive(Clone, Debug)]
pub struct Ring<T> {
    items: VecDeque<T>,
    cap: usize,
}

impl<T> Ring<T> {
    pub fn new(cap: usize) -> Self {
        Self { items: VecDeque::with_capacity(cap.min(4096)), cap: cap.max(1) }
    }
    pub fn push(&mut self, item: T) {
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(item);
    }
    pub fn extend(&mut self, items: impl IntoIterator<Item = T>) {
        for item in items {
            self.push(item);
        }
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn capacity(&self) -> usize {
        self.cap
    }
    pub fn clear(&mut self) {
        self.items.clear();
    }
    /// Oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + ExactSizeIterator {
        self.items.iter()
    }
    /// Newest first.
    pub fn newest(&self) -> impl Iterator<Item = &T> {
        self.items.iter().rev()
    }
    pub fn last(&self) -> Option<&T> {
        self.items.back()
    }
}

impl<T> Default for Ring<T> {
    fn default() -> Self {
        Ring::new(TrafficState::CAPACITY)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogEntry {
    pub id: u64,
    /// Unix milliseconds.
    pub ts_ms: i64,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub model: String,
    pub provider: String,
    pub client: String,
    pub account: String,
    pub latency_ms: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub error: Option<String>,
    /// Raw line or JSON for the inspector.
    pub raw: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusFilter {
    #[default]
    All,
    S2xx,
    S429,
    S5xx,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 4] = [StatusFilter::All, StatusFilter::S2xx, StatusFilter::S429, StatusFilter::S5xx];
    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => "All",
            StatusFilter::S2xx => "2xx",
            StatusFilter::S429 => "429",
            StatusFilter::S5xx => "5xx",
        }
    }
    pub fn matches(self, status: u16) -> bool {
        match self {
            StatusFilter::All => true,
            StatusFilter::S2xx => (200..300).contains(&status),
            StatusFilter::S429 => status == 429,
            StatusFilter::S5xx => (500..600).contains(&status),
        }
    }
    pub fn index(self) -> usize {
        StatusFilter::ALL.iter().position(|f| *f == self).unwrap_or(0)
    }
}

/// A filter pushed from Usage ("show this model's requests").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossFilter {
    pub dimension: GroupBy,
    pub value: String,
}

impl CrossFilter {
    pub fn matches(&self, e: &LogEntry) -> bool {
        let field = match self.dimension {
            GroupBy::Client => &e.client,
            GroupBy::Provider => &e.provider,
            GroupBy::Model => &e.model,
            GroupBy::Account => &e.account,
        };
        field == &self.value
    }
}

#[derive(Clone)]
pub struct TrafficState {
    pub entries: Ring<LogEntry>,
    pub status_filter: StatusFilter,
    pub search: TextEdit,
    pub cross_filter: Option<CrossFilter>,
    pub selected: Option<u64>,
    pub paused: bool,
    pub follow_tail: bool,
    /// Requests per minute over the last minute, for the rail badge.
    pub rate_per_min: f32,
    pub error: Option<String>,
    /// Incremental log cursor from the backend.
    pub cursor: Option<i64>,
    /// Opaque next-cursor string from v8 logs API.
    pub next_cursor: Option<String>,
    pub loading: bool,
    pub error_files_open: bool,
    pub error_files: Vec<ErrorLogFile>,
    /// App clock timestamp of the last automatic live poll (per-session, cleared on logout).
    pub last_poll_at: Option<f64>,
}

impl TrafficState {
    pub const CAPACITY: usize = 2_000;

    /// Entries passing the status filter, cross filter and search, newest first.
    pub fn visible(&self) -> impl Iterator<Item = &LogEntry> {
        let needle = self.search.text.trim().to_lowercase();
        self.entries.newest().filter(move |e| {
            self.status_filter.matches(e.status)
                && self.cross_filter.as_ref().is_none_or(|f| f.matches(e))
                && (needle.is_empty()
                    || e.path.to_lowercase().contains(&needle)
                    || e.model.to_lowercase().contains(&needle)
                    || e.provider.to_lowercase().contains(&needle)
                    || e.client.to_lowercase().contains(&needle))
        })
    }

    pub fn selected_entry(&self) -> Option<&LogEntry> {
        let id = self.selected?;
        self.entries.iter().find(|e| e.id == id)
    }
}

impl Default for TrafficState {
    fn default() -> Self {
        Self {
            entries: Ring::new(Self::CAPACITY),
            status_filter: StatusFilter::All,
            search: TextEdit::new(""),
            cross_filter: None,
            selected: None,
            paused: false,
            follow_tail: true,
            rate_per_min: 0.0,
            error: None,
            cursor: None,
            next_cursor: None,
            loading: false,
            error_files_open: false,
            error_files: Vec::new(),
            last_poll_at: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Quotas
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QuotaStatusFilter {
    #[default]
    All,
    Enabled,
    Disabled,
    Problem,
}

impl QuotaStatusFilter {
    pub const ALL: [QuotaStatusFilter; 4] = [
        QuotaStatusFilter::All,
        QuotaStatusFilter::Enabled,
        QuotaStatusFilter::Disabled,
        QuotaStatusFilter::Problem,
    ];
    pub fn label(self) -> &'static str {
        match self {
            QuotaStatusFilter::All => "All",
            QuotaStatusFilter::Enabled => "Enabled",
            QuotaStatusFilter::Disabled => "Disabled",
            QuotaStatusFilter::Problem => "Problem",
        }
    }
    pub fn index(self) -> usize {
        QuotaStatusFilter::ALL.iter().position(|f| *f == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QuotaSort {
    #[default]
    Headroom,
    ResetSoonest,
    Provider,
    Name,
}

impl QuotaSort {
    pub const ALL: [QuotaSort; 4] = [QuotaSort::Headroom, QuotaSort::ResetSoonest, QuotaSort::Provider, QuotaSort::Name];
    pub fn label(self) -> &'static str {
        match self {
            QuotaSort::Headroom => "Lowest headroom",
            QuotaSort::ResetSoonest => "Reset soonest",
            QuotaSort::Provider => "Provider",
            QuotaSort::Name => "Name",
        }
    }
    pub fn index(self) -> usize {
        QuotaSort::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuotaWindow {
    /// "5-hour limit", "Weekly limit", "Weekly Fable 5 limit", …
    pub name: String,
    /// 0.0..=1.0 of the window used.
    pub used: f32,
    /// Unix seconds.
    pub resets_at: Option<i64>,
    /// Optional explicit status text (e.g. "91% remaining", "Quota available", "98%").
    pub status_text: Option<String>,
    /// Optional explicit reset readout (e.g. "Refreshes in 3h 45m", "11/30, 23:59 · in 1 day").
    pub reset_label: Option<String>,
}

/// Grouped set of quota meters inside a card (e.g. "GEMINI MODELS", "CLAUDE AND GPT MODELS").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuotaWindowGroup {
    pub heading: Option<String>,
    pub windows: Vec<QuotaWindow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuotaCard {
    pub id: String,
    pub provider: String,
    pub account: String,
    pub label: String,
    pub filename: String,
    pub plan: Option<String>,
    pub extra_usage_status: Option<String>,
    pub extra_usage_detail: Option<String>,
    pub file_size: Option<String>,
    pub modified_at: Option<String>,
    pub success_count: u64,
    pub failure_count: u64,
    /// Up to 20 recent request slots: `None` = unused, `Some(true)` = ok, `Some(false)` = failure.
    pub recent_requests: Vec<Option<bool>>,
    pub disabled: bool,
    pub selected: bool,
    pub models: Vec<String>,
    pub groups: Vec<QuotaWindowGroup>,
    pub windows: Vec<QuotaWindow>,
    pub error: Option<String>,
    pub loading: bool,
}

impl QuotaCard {
    /// All quota windows across `groups` and flat `windows`.
    pub fn all_windows(&self) -> Vec<&QuotaWindow> {
        let mut out: Vec<&QuotaWindow> = self.groups.iter().flat_map(|g| g.windows.iter()).collect();
        out.extend(self.windows.iter());
        out
    }
    /// Remaining fraction of the tightest window.
    pub fn headroom(&self) -> f32 {
        self.all_windows().into_iter().map(|w| 1.0 - w.used.clamp(0.0, 1.0)).fold(1.0, f32::min)
    }
    pub fn next_reset(&self) -> Option<i64> {
        self.all_windows().into_iter().filter_map(|w| w.resets_at).min()
    }
    pub fn is_problem(&self) -> bool {
        self.error.is_some() || (!self.disabled && !self.all_windows().is_empty() && self.headroom() < QuotasState::LOW_HEADROOM)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResetEvent {
    pub card_id: String,
    pub window: String,
    pub at: i64,
}

#[derive(Clone)]
pub struct QuotasState {
    pub provider_tab: String,
    pub status_filter: QuotaStatusFilter,
    pub search: TextEdit,
    pub sort: QuotaSort,
    pub sort_menu_open: bool,
    pub display_menu_open: bool,
    pub display_compact: bool,
    pub show_requests_bar: bool,
    pub show_quota_box: bool,
    pub models_modal_card: Option<String>,
    pub confirm_delete_card: Option<String>,
    pub model_rules_open: bool,
    pub cards: Vec<QuotaCard>,
    pub timeline: Vec<ResetEvent>,
    pub loading: bool,
    pub error: Option<String>,
    pub updated_at: Option<i64>,
}

impl Default for QuotasState {
    fn default() -> Self {
        Self {
            provider_tab: "all".to_owned(),
            status_filter: QuotaStatusFilter::All,
            search: TextEdit::new(""),
            sort: QuotaSort::Headroom,
            sort_menu_open: false,
            display_menu_open: false,
            display_compact: false,
            show_requests_bar: true,
            show_quota_box: true,
            models_modal_card: None,
            confirm_delete_card: None,
            model_rules_open: true,
            cards: Vec::new(),
            timeline: Vec::new(),
            loading: false,
            error: None,
            updated_at: None,
        }
    }
}

impl QuotasState {
    /// Headroom below which a credential counts as "low" (rail warning badge).
    pub const LOW_HEADROOM: f32 = 0.15;

    pub fn low_headroom_count(&self) -> usize {
        self.cards
            .iter()
            .filter(|c| !c.disabled && !c.all_windows().is_empty() && c.headroom() < Self::LOW_HEADROOM)
            .count()
    }

    pub fn sorted(&self) -> Vec<&QuotaCard> {
        let needle = self.search.text.trim().to_lowercase();
        let mut cards: Vec<&QuotaCard> = self
            .cards
            .iter()
            .filter(|c| {
                (self.provider_tab == "all" || c.provider.eq_ignore_ascii_case(&self.provider_tab))
                    && match self.status_filter {
                        QuotaStatusFilter::All => true,
                        QuotaStatusFilter::Enabled => !c.disabled,
                        QuotaStatusFilter::Disabled => c.disabled,
                        QuotaStatusFilter::Problem => c.is_problem(),
                    }
                    && (needle.is_empty()
                        || c.label.to_lowercase().contains(&needle)
                        || c.account.to_lowercase().contains(&needle)
                        || c.filename.to_lowercase().contains(&needle)
                        || c.provider.to_lowercase().contains(&needle)
                        || c.error.as_deref().unwrap_or("").to_lowercase().contains(&needle))
            })
            .collect();
        match self.sort {
            QuotaSort::Headroom => cards.sort_by(|a, b| a.headroom().total_cmp(&b.headroom())),
            QuotaSort::ResetSoonest => cards.sort_by_key(|c| c.next_reset().unwrap_or(i64::MAX)),
            QuotaSort::Provider => cards.sort_by(|a, b| (&a.provider, &a.label).cmp(&(&b.provider, &b.label))),
            QuotaSort::Name => cards.sort_by(|a, b| a.label.cmp(&b.label)),
        }
        cards
    }
}

// ---------------------------------------------------------------------------------------------
// Routing
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Strategy {
    #[default]
    RoundRobin,
    WeightedRoundRobin,
    FillFirst,
}

impl Strategy {
    pub const ALL: [Strategy; 3] = [Strategy::RoundRobin, Strategy::WeightedRoundRobin, Strategy::FillFirst];
    /// The v8 config value.
    pub fn config_value(self) -> &'static str {
        match self {
            Strategy::RoundRobin => "round-robin",
            Strategy::WeightedRoundRobin => "weighted-round-robin",
            Strategy::FillFirst => "fill-first",
        }
    }
    pub fn from_config(value: &str) -> Option<Strategy> {
        Strategy::ALL.into_iter().find(|s| s.config_value() == value)
    }
    pub fn label(self) -> &'static str {
        match self {
            Strategy::RoundRobin => "Round robin",
            Strategy::WeightedRoundRobin => "Weighted",
            Strategy::FillFirst => "Fill first",
        }
    }
    pub fn index(self) -> usize {
        Strategy::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoolMember {
    pub credential_id: String,
    pub label: String,
    pub weight: u32,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pool {
    pub name: String,
    pub provider: String,
    pub members: Vec<PoolMember>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelAlias {
    pub from: String,
    pub to: String,
    pub provider: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exclusion {
    /// Provider id or credential id the rule applies to.
    pub scope: String,
    pub pattern: String,
}

/// Outcome of `routingApi.applyPlan`: saves are not atomic, so every change is reported as
/// applied, failed, or never attempted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApplyReport {
    pub applied: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub unattempted: Vec<String>,
}

impl ApplyReport {
    pub fn is_partial(&self) -> bool {
        !self.failed.is_empty() || !self.unattempted.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ApplyStatus {
    #[default]
    Idle,
    Applying,
    Done(ApplyReport),
}

#[derive(Clone)]
pub struct RoutingState {
    pub strategy: Strategy,
    pub pools: Vec<Pool>,
    pub aliases: Vec<ModelAlias>,
    pub exclusions: Vec<Exclusion>,
    pub new_alias_from: TextEdit,
    pub new_alias_to: TextEdit,
    pub new_alias_provider: TextEdit,
    pub new_excl_scope: TextEdit,
    pub new_excl_pattern: TextEdit,
    pub selected_pool: Option<usize>,
    /// Edits not yet applied.
    pub dirty: bool,
    pub apply: ApplyStatus,
    pub loading: bool,
    pub error: Option<String>,
}

impl Default for RoutingState {
    fn default() -> Self {
        Self {
            strategy: Strategy::WeightedRoundRobin,
            pools: Vec::new(),
            aliases: Vec::new(),
            exclusions: Vec::new(),
            new_alias_from: TextEdit::new(""),
            new_alias_to: TextEdit::new(""),
            new_alias_provider: TextEdit::new(""),
            new_excl_scope: TextEdit::new(""),
            new_excl_pattern: TextEdit::new(""),
            selected_pool: None,
            dirty: false,
            apply: ApplyStatus::Idle,
            loading: false,
            error: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AuthMethod {
    #[default]
    OAuth,
    ApiKey,
    AuthFile,
}

impl AuthMethod {
    pub const ALL: [AuthMethod; 3] = [AuthMethod::OAuth, AuthMethod::ApiKey, AuthMethod::AuthFile];
    pub fn label(self) -> &'static str {
        match self {
            AuthMethod::OAuth => "OAuth",
            AuthMethod::ApiKey => "API key",
            AuthMethod::AuthFile => "Auth file",
        }
    }
}

/// A provider brand the Quick-Add wizard offers, with the methods it supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Brand {
    /// Provider / OAuth id as the backend names it.
    pub id: &'static str,
    pub name: &'static str,
    pub methods: &'static [AuthMethod],
}

use AuthMethod::{ApiKey, AuthFile, OAuth};

/// Brands from `src/features/providers/descriptors.ts` and `src/features/oauth/providers.ts`.
pub const BRANDS: &[Brand] = &[
    Brand { id: "claude", name: "Claude", methods: &[OAuth, ApiKey, AuthFile] },
    Brand { id: "codex", name: "Codex / OpenAI", methods: &[OAuth, ApiKey, AuthFile] },
    Brand { id: "gemini", name: "Gemini", methods: &[ApiKey, AuthFile] },
    Brand { id: "antigravity", name: "Antigravity", methods: &[OAuth, AuthFile] },
    Brand { id: "vertex", name: "Vertex AI", methods: &[ApiKey, AuthFile] },
    Brand { id: "xai", name: "xAI", methods: &[OAuth, ApiKey, AuthFile] },
    Brand { id: "kimi", name: "Kimi", methods: &[OAuth, ApiKey, AuthFile] },
    Brand { id: "copilot", name: "GitHub Copilot", methods: &[OAuth, AuthFile] },
    Brand { id: "openaiCompatibility", name: "OpenAI-compatible", methods: &[ApiKey] },
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WizardStep {
    #[default]
    Brand,
    Method,
    Details,
    Review,
}

/// The unified Quick-Add Provider wizard (also opened from ⌘K "Add provider…").
#[derive(Clone)]
pub struct QuickAdd {
    pub open: bool,
    pub step: WizardStep,
    pub brand: Option<&'static str>,
    pub method: AuthMethod,
    pub label: TextEdit,
    pub api_key: TextEdit,
    pub base_url: TextEdit,
    pub proxy_url: TextEdit,
    pub prefix: TextEdit,
    pub priority: TextEdit,
    pub test_model: TextEdit,
    pub cloak: bool,
    pub websockets: bool,
    /// OAuth: the URL the user opens, and the state the backend polls.
    pub oauth_url: Option<String>,
    pub oauth_state: Option<String>,
    /// Auth file picked for upload (file name, bytes) or pasted JSON.
    pub auth_file: Option<(String, Vec<u8>)>,
    pub auth_file_paste: TextEdit,
    pub test_result: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
}

impl Default for QuickAdd {
    fn default() -> Self {
        Self {
            open: false,
            step: WizardStep::Brand,
            brand: Some("claude"),
            method: AuthMethod::OAuth,
            label: TextEdit::new(""),
            api_key: TextEdit::new(""),
            base_url: TextEdit::new(""),
            proxy_url: TextEdit::new(""),
            prefix: TextEdit::new(""),
            priority: TextEdit::new("1"),
            test_model: TextEdit::new(""),
            cloak: false,
            websockets: false,
            oauth_url: None,
            oauth_state: None,
            auth_file: None,
            auth_file_paste: TextEdit::new(""),
            test_result: None,
            busy: false,
            error: None,
        }
    }
}

impl QuickAdd {
    pub fn brand(&self) -> Option<&'static Brand> {
        let id = self.brand?;
        BRANDS.iter().find(|b| b.id == id)
    }
    pub fn reset(&mut self) {
        *self = QuickAdd::default();
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderSummary {
    pub id: String,
    pub brand: String,
    pub label: String,
    pub method: AuthMethod,
    pub disabled: bool,
    pub status: Tone,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelEntry {
    pub id: String,
    pub owned_by: String,
    pub provider: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub trusted: bool,
}

#[derive(Clone)]
pub struct BackupState {
    pub include_secrets: bool,
    pub exporting: bool,
    pub importing: bool,
    pub last_export: Option<String>,
    pub import_input: TextEdit,
    /// Summary of a picked bundle before it is applied.
    pub import_preview: Option<String>,
    pub diff_lines: Vec<String>,
    pub error: Option<String>,
}

impl Default for BackupState {
    fn default() -> Self {
        Self {
            include_secrets: false,
            exporting: false,
            importing: false,
            last_export: None,
            import_input: TextEdit::new(""),
            import_preview: None,
            diff_lines: Vec::new(),
            error: None,
        }
    }
}

#[derive(Clone)]
pub struct SettingsState {
    pub tab: SettingsTab,
    pub quick_add: QuickAdd,
    pub providers: Vec<ProviderSummary>,
    pub proxy_keys: Vec<String>,
    pub new_proxy_key: TextEdit,
    pub reveal_keys: bool,
    /// Runtime config toggles & YAML editor.
    pub config_etag: Option<String>,
    pub debug: bool,
    pub request_log: bool,
    pub logging_to_file: bool,
    pub ws_auth: bool,
    pub force_model_prefix: bool,
    pub request_retry: u32,
    pub proxy_url: TextEdit,
    pub config_raw_mode: bool,
    pub config_yaml: TextEdit,
    pub config_saved: String,
    pub models: Vec<ModelEntry>,
    pub model_filter: TextEdit,
    pub plugins: Vec<PluginInfo>,
    pub backup: BackupState,
    pub version_check: Option<String>,
    pub checking_version: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// Monotonic counter guarding cross-tab async races.
    pub request_id: u64,
    /// True once `/config` has been loaded for this session (prevents saving struct defaults).
    pub config_loaded: bool,
    /// Pending destructive delete confirmation target (`provider:<id>` or `key:<idx>`).
    pub confirm_delete: Option<String>,
}

impl SettingsState {
    pub fn config_dirty(&self) -> bool {
        self.config_yaml.text != self.config_saved
    }
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            tab: SettingsTab::Providers,
            quick_add: QuickAdd::default(),
            providers: Vec::new(),
            proxy_keys: Vec::new(),
            new_proxy_key: TextEdit::new(""),
            reveal_keys: false,
            config_etag: None,
            debug: false,
            request_log: true,
            logging_to_file: false,
            ws_auth: false,
            force_model_prefix: false,
            request_retry: 3,
            proxy_url: TextEdit::new(""),
            config_raw_mode: false,
            config_yaml: TextEdit::new(""),
            config_saved: String::new(),
            models: Vec::new(),
            model_filter: TextEdit::new(""),
            plugins: Vec::new(),
            backup: BackupState::default(),
            version_check: None,
            checking_version: false,
            loading: false,
            error: None,
            request_id: 0,
            config_loaded: false,
            confirm_delete: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Overlays: toasts and the ⌘K palette
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub tone: Tone,
    pub text: String,
    /// App clock seconds (`poll`'s clock) after which it is dropped; `None` until first poll.
    pub expires_at: Option<f64>,
}

#[derive(Clone)]
pub struct CommandPalette {
    pub open: bool,
    pub query: TextEdit,
    pub highlighted: usize,
}

impl Default for CommandPalette {
    fn default() -> Self {
        Self { open: false, query: TextEdit::new(""), highlighted: 0 }
    }
}

// ---------------------------------------------------------------------------------------------
// Root
// ---------------------------------------------------------------------------------------------

/// The whole app's state.
pub struct AppState {
    pub route: Route,
    pub theme_mode: ThemeMode,
    pub rail_collapsed: bool,
    pub about_open: bool,
    pub palette: CommandPalette,
    pub session: Session,
    pub usage: UsageState,
    pub traffic: TrafficState,
    pub quotas: QuotasState,
    pub routing: RoutingState,
    pub settings: SettingsState,
    pub toasts: Vec<Toast>,
    pub next_toast_id: u64,
    /// Lands async results on the UI thread (`handle.update_if`). `None` headless / in tests.
    pub handle: Option<AppHandle<AppState>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            route: hash::read().unwrap_or_default(),
            theme_mode: ThemeMode::System,
            rail_collapsed: false,
            about_open: false,
            palette: CommandPalette::default(),
            session: Session::default(),
            usage: UsageState::default(),
            traffic: TrafficState::default(),
            quotas: QuotasState::default(),
            routing: RoutingState::default(),
            settings: SettingsState::default(),
            toasts: Vec::new(),
            next_toast_id: 1,
            handle: None,
        }
    }
}

impl AppState {
    /// Seconds a toast stays up.
    pub const TOAST_SECONDS: f64 = 4.0;

    pub fn new(handle: Option<AppHandle<AppState>>) -> Self {
        Self { handle, ..Self::default() }
    }

    /// Goes to `route` and mirrors it into the URL hash on the web. Plugin routes are gated on
    /// backend support: without it, the Plugins tab redirects to Providers.
    pub fn navigate(&mut self, route: Route) {
        let route = match route {
            Route::Settings(SettingsTab::Plugins) if !self.session.plugins_supported => {
                Route::Settings(SettingsTab::Providers)
            }
            other => other,
        };
        if let Route::Settings(tab) = route {
            self.settings.tab = tab;
        }
        self.route = route;
        self.about_open = false;
        self.palette.open = false;
        hash::write(route);
    }

    /// Opens a Settings tab.
    pub fn open_settings(&mut self, tab: SettingsTab) {
        self.navigate(Route::Settings(tab));
    }

    /// Usage → Traffic cross-filter ("show these requests").
    pub fn show_traffic_for(&mut self, dimension: GroupBy, value: impl Into<String>) {
        self.traffic.cross_filter = Some(CrossFilter { dimension, value: value.into() });
        self.navigate(Route::Traffic);
    }

    pub fn toast(&mut self, tone: Tone, text: impl Into<String>) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast { id, tone, text: text.into(), expires_at: None });
        // Keep the stack short.
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    /// Stamps new toasts and drops expired ones; returns (changed, seconds until the next expiry).
    pub fn tick_toasts(&mut self, now: f64) -> (bool, Option<f64>) {
        let mut changed = false;
        for t in &mut self.toasts {
            if t.expires_at.is_none() {
                t.expires_at = Some(now + Self::TOAST_SECONDS);
            }
        }
        let before = self.toasts.len();
        self.toasts.retain(|t| t.expires_at.is_some_and(|at| at > now));
        changed |= self.toasts.len() != before;
        let next = self.toasts.iter().filter_map(|t| t.expires_at).map(|at| at - now).fold(None, |m: Option<f64>, d| {
            Some(m.map_or(d, |m| m.min(d)))
        });
        (changed, next)
    }

    /// Lands a connection attempt. Ignored when `revision` is stale (the user disconnected or
    /// started another attempt meanwhile). Returns whether it applied.
    pub fn finish_connect(&mut self, revision: u64, result: Result<ConnectInfo, String>) -> bool {
        if !self.session.is_current(revision) {
            return false;
        }
        match result {
            Ok(info) => {
                self.session.status = ConnStatus::Connected;
                self.session.server_version = info.server_version;
                self.session.server_build_date = info.server_build_date;
                self.session.plugins_supported = info.plugins_supported;
                self.session.login.error = None;
                if !self.session.login.remember {
                    self.session.login.management_key.clear();
                }
            }
            Err(err) => {
                self.session.status = ConnStatus::Error(err.clone());
                self.session.login.error = Some(err);
            }
        }
        true
    }

    /// Logs out: invalidates in-flight work and clears every session-scoped cache.
    pub fn logout(&mut self) {
        self.session.disconnect();
        self.usage = UsageState::default();
        self.traffic = TrafficState::default();
        self.quotas = QuotasState::default();
        self.routing = RoutingState::default();
        self.settings = SettingsState::default();
        self.about_open = false;
        self.palette.open = false;
        // Toasts and view-side baseline/summary caches don't outlive the session.
        self.toasts.clear();
        crate::views::routing::clear_cache();
        crate::views::usage::clear_cache();
    }

    /// Number shown on the rail's Settings badge.
    pub fn provider_count(&self) -> usize {
        self.settings.providers.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_round_trips_every_route() {
        let mut routes: Vec<Route> = Route::PRIMARY.to_vec();
        routes.extend(SettingsTab::ALL.map(Route::Settings));
        for r in routes {
            assert_eq!(Route::from_hash(&r.to_hash()), Some(r), "{r:?}");
        }
        assert_eq!(Route::from_hash(""), Some(Route::Usage));
        assert_eq!(Route::from_hash("#/settings"), Some(Route::Settings(SettingsTab::Providers)));
        assert_eq!(Route::from_hash("#/nope"), None);
    }

    #[test]
    fn ring_drops_oldest() {
        let mut r = Ring::new(3);
        r.extend([1, 2, 3, 4]);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), vec![2, 3, 4]);
        assert_eq!(r.newest().next(), Some(&4));
    }

    #[test]
    fn stale_connect_is_dropped() {
        let mut s = AppState::default();
        let old = s.session.begin_connect();
        let new = s.session.begin_connect();
        assert!(!s.finish_connect(old, Ok(ConnectInfo::default())));
        assert_eq!(s.session.status, ConnStatus::Connecting);
        assert!(s.finish_connect(new, Ok(ConnectInfo { server_version: Some("8.4.2".into()), ..Default::default() })));
        assert!(s.session.connected());
        assert_eq!(s.session.version_label(), "v8.4");
    }

    #[test]
    fn status_filter_classes() {
        assert!(StatusFilter::S2xx.matches(204));
        assert!(!StatusFilter::S2xx.matches(429));
        assert!(StatusFilter::S429.matches(429));
        assert!(StatusFilter::S5xx.matches(503));
    }

    #[test]
    fn begin_connect_normalizes_base_url() {
        let mut s = AppState::default();
        s.session.login.base_url = TextEdit::new("  localhost:8317/v8/management/ ");
        s.session.login.management_key = TextEdit::new("k");
        s.session.begin_connect();
        assert_eq!(s.session.base_url, "http://localhost:8317");
    }

    #[test]
    fn logout_clears_key_toasts_and_traffic_poll() {
        let mut s = AppState::default();
        s.session.login.management_key = TextEdit::new("secret");
        s.session.login.remember = true;
        let rev = s.session.begin_connect();
        assert!(s.finish_connect(rev, Ok(ConnectInfo::default())));
        s.traffic.last_poll_at = Some(12.0);
        s.toast(Tone::Ok, "Saved");
        s.logout();
        assert!(s.session.login.management_key.text.is_empty());
        assert!(s.session.management_key.is_empty());
        assert!(s.toasts.is_empty());
        assert_eq!(s.traffic.last_poll_at, None);
        assert!(!s.session.connected());
    }

    #[test]
    fn plugins_route_is_gated_on_backend_support() {
        let mut s = AppState::default();
        s.navigate(Route::Settings(SettingsTab::Plugins));
        assert_eq!(s.route, Route::Settings(SettingsTab::Providers));
        assert_eq!(s.settings.tab, SettingsTab::Providers);
        s.session.plugins_supported = true;
        s.navigate(Route::Settings(SettingsTab::Plugins));
        assert_eq!(s.route, Route::Settings(SettingsTab::Plugins));
    }

    #[test]
    fn toasts_expire() {
        let mut s = AppState::default();
        s.toast(Tone::Ok, "Saved");
        let (_, next) = s.tick_toasts(10.0);
        assert_eq!(next, Some(AppState::TOAST_SECONDS));
        let (changed, _) = s.tick_toasts(10.0 + AppState::TOAST_SECONDS + 0.1);
        assert!(changed && s.toasts.is_empty());
    }
}
