//! CLI Proxy API Management Center on Rune: a GPU-rendered Rust UI for native windows and the
//! web (WebGPU + WASM). `start()` is the entry point for both.
//!
//! - [`theme`]: palettes, type, metrics, icons and the rune-kit `Kit`.
//! - [`state`]: routes, session (revision guard), per-view state, hash routing.
//! - [`shell`]: navigation rail, view dispatch, ⌘K quick actions, toasts, key handling.
//! - [`views`]: one module per destination plus shared page helpers.
//! - [`api`]: the v8 Management API client and normalizers (Wave 1 builder #2).

#![forbid(unsafe_code)]

pub mod api;
pub mod shell;
pub mod state;
pub mod theme;
pub mod views;

use rune::{App, AppSpec};

use state::{AppState, ConnStatus, Route, SettingsTab};

/// Initial window size (points) natively; the web canvas fills the viewport.
pub const WINDOW_SIZE: (f32, f32) = (1280.0, 820.0);

fn connected(s: &mut AppState) {
    // Snapshot scenes render demo data only: without a UI handle no view can start live HTTP
    // requests (the Traffic poll, route loaders), so a scene never sits on "Refreshing…".
    s.handle = None;
    s.session.status = ConnStatus::Connected;
    s.session.base_url = "http://localhost:8317".into();
    s.session.server_version = Some("8.4.0".into());
    s.session.server_build_date = Some("2026-11-20".into());
    s.session.plugins_supported = true;
    demo::populate(s);
}

/// A named headless-snapshot state.
pub type Scene = (&'static str, fn(&mut AppState));

/// Named states for headless snapshots: `cargo run -- --snap out.png --scene traffic`.
pub const SCENES: &[Scene] = &[
    ("login", |s| s.session.status = ConnStatus::Disconnected),
    ("login-error", |s| {
        s.session.status = ConnStatus::Error("legacy".into());
        s.session.login.management_key = rune::TextEdit::new("demo-management-key");
        s.session.login.error =
            Some(views::login::describe_error(&api::ApiError::LegacyBackend, "http://localhost:8317"));
    }),
    ("usage", |s| {
        connected(s);
        s.route = Route::Usage;
    }),
    ("traffic", |s| {
        connected(s);
        s.route = Route::Traffic;
    }),
    ("quotas", |s| {
        connected(s);
        s.route = Route::Quotas;
    }),
    ("routing", |s| {
        connected(s);
        s.route = Route::Routing;
    }),
    ("settings", |s| {
        connected(s);
        s.route = Route::Settings(SettingsTab::Providers);
        s.settings.tab = SettingsTab::Providers;
    }),
    ("about", |s| {
        connected(s);
        s.about_open = true;
    }),
    ("palette", |s| {
        connected(s);
        s.palette.open = true;
    }),
    ("collapsed", |s| {
        connected(s);
        s.rail_collapsed = true;
    }),
    ("light", |s| {
        connected(s);
        s.theme_mode = theme::ThemeMode::Light;
    }),
];

/// Clean, redacted demo data for headless snapshots and tests. Every account is an
/// `@example.com` address and every key is an obvious placeholder: never real credentials.
pub mod demo {
    use crate::state::*;
    use crate::theme::Tone;

    const HOUR: i64 = 3600;

    /// Fills every view's state with demo data, relative to the current time.
    pub fn populate(s: &mut AppState) {
        let now = crate::api::http::now_ms() / 1000;
        usage(&mut s.usage, now);
        traffic(&mut s.traffic, now);
        quotas(&mut s.quotas, now);
        routing(&mut s.routing);
        settings(&mut s.settings);
    }

    /// Demo prices per token (USD): input, output, cache read.
    const PRICE: (f64, f64, f64) = (3.0e-6, 15.0e-6, 0.3e-6);

    fn cost(input: u64, output: u64, cache_read: u64) -> f64 {
        input as f64 * PRICE.0 + output as f64 * PRICE.1 + cache_read as f64 * PRICE.2
    }

    /// 12 two-hour buckets over the last day, 4 clients.
    pub fn usage(u: &mut UsageState, now: i64) {
        let requests: [u64; 12] = [42, 31, 18, 12, 25, 68, 112, 140, 128, 96, 120, 88];
        let p50: [f64; 12] = [760.0, 740.0, 690.0, 700.0, 720.0, 810.0, 880.0, 940.0, 910.0, 850.0, 870.0, 820.0];
        let start = (now / (2 * HOUR)) * (2 * HOUR) - 11 * 2 * HOUR;
        u.range = UsageRange::H24;
        u.group_by = GroupBy::Client;
        u.series = requests
            .iter()
            .enumerate()
            .map(|(i, &r)| {
                let input = r * 3_150 + (i as u64 * 977) % 4_000;
                let output = r * 840 + (i as u64 * 331) % 1_500;
                let cache_read = r * 18_400 + (i as u64 * 2_113) % 20_000;
                UsagePoint {
                    ts: start + i as i64 * 2 * HOUR,
                    cache_read,
                    input,
                    output,
                    requests: r,
                    cost: cost(input, output, cache_read),
                }
            })
            .collect();
        u.series_p50_ms = p50.to_vec();
        u.series_p95_ms = p50.iter().map(|v| v * 3.4).collect();
        let total_req: u64 = u.series.iter().map(|p| p.requests).sum();
        let input: u64 = u.series.iter().map(|p| p.input).sum();
        let output: u64 = u.series.iter().map(|p| p.output).sum();
        let cache_read: u64 = u.series.iter().map(|p| p.cache_read).sum();
        u.totals = UsageTotals {
            requests: total_req,
            failed: 23,
            sessions: 64,
            cache_read,
            input,
            output,
            cost: cost(input, output, cache_read),
            cache_savings: cache_read as f64 * (PRICE.0 - PRICE.2),
            p50_ms: Some(840.0),
            p95_ms: Some(2_910.0),
        };
        let clients = [
            ("claude-code", "Claude Code", "claude-sonnet-4-5", 0.46, 910.0),
            ("codex-cli", "Codex CLI", "gpt-5.1-codex", 0.28, 1_040.0),
            ("gemini-cli", "Gemini CLI", "gemini-3-pro-preview", 0.17, 690.0),
            ("cursor", "Cursor", "claude-haiku-4-5", 0.09, 430.0),
        ];
        u.rows = clients
            .iter()
            .map(|&(key, label, model, share, p50)| {
                let part = |v: u64| (v as f64 * share).round() as u64;
                let (i, o, c) = (part(input), part(output), part(cache_read));
                UsageRow {
                    key: key.into(),
                    label: label.into(),
                    top_model: Some(model.into()),
                    requests: part(total_req),
                    cache_read: c,
                    input: i,
                    output: o,
                    cost: cost(i, o, c),
                    p50_ms: Some(p50),
                    p95_ms: Some(p50 * 3.2),
                }
            })
            .collect();
        u.updated_at = Some(now);
        u.loading = false;
        u.error = None;
    }

    /// One demo request: status, path, model, provider, client, latency, tokens in/out, error.
    type DemoRequest = (u16, &'static str, &'static str, &'static str, &'static str, u32, u64, u64, Option<&'static str>);

    /// 8 recent requests (200 / 429 / 500), the 429 selected in the inspector.
    pub fn traffic(t: &mut TrafficState, now: i64) {
        let rows: [DemoRequest; 8] = [
            (200, "/v1/messages", "claude-sonnet-4-5", "claude", "claude-code", 1_840, 24_310, 1_204, None),
            (200, "/v1/responses", "gpt-5.1-codex", "codex", "codex-cli", 2_610, 18_022, 2_381, None),
            (
                429,
                "/v1/messages",
                "claude-opus-4-1",
                "claude",
                "claude-code",
                312,
                0,
                0,
                Some("rate_limit_error: weekly limit reached; retry after 2h 14m"),
            ),
            (
                200,
                "/v1beta/models/gemini-3-pro-preview:streamGenerateContent",
                "gemini-3-pro-preview",
                "antigravity",
                "gemini-cli",
                1_120,
                9_870,
                744,
                None,
            ),
            (500, "/v1/chat/completions", "kimi-k2", "kimi", "cursor", 5_004, 3_200, 0, Some("upstream_error: connection reset by peer")),
            (200, "/v1/messages", "claude-haiku-4-5", "claude", "cursor", 640, 4_120, 388, None),
            (200, "/v1/responses", "gpt-5.1", "codex", "codex-cli", 1_930, 12_660, 1_502, None),
            (200, "/v1/messages", "claude-sonnet-4-5", "claude", "claude-code", 2_240, 31_005, 2_017, None),
        ];
        t.entries.clear();
        for (i, (status, path, model, provider, client, latency, tin, tout, err)) in rows.into_iter().enumerate() {
            let id = 9_000 + i as u64;
            let account = match provider {
                "claude" => "demo-claude@example.com",
                "codex" => "demo-codex@example.com",
                "antigravity" => "demo-antigravity@example.com",
                _ => "demo-kimi@example.com",
            };
            let raw = serde_json::json!({
                "id": format!("req_demo_{id}"),
                "method": "POST",
                "path": path,
                "status": status,
                "model": model,
                "provider": provider,
                "client": client,
                "account": account,
                "latency_ms": latency,
                "usage": { "input_tokens": tin, "output_tokens": tout },
                "error": err,
            });
            t.entries.push(LogEntry {
                id,
                ts_ms: (now - (8 - i as i64) * 37) * 1000,
                method: "POST".into(),
                path: path.into(),
                status,
                model: model.into(),
                provider: provider.into(),
                client: client.into(),
                account: account.into(),
                latency_ms: latency,
                tokens_in: tin,
                tokens_out: tout,
                error: err.map(str::to_owned),
                raw: serde_json::to_string_pretty(&raw).unwrap_or_default(),
            });
        }
        t.selected = Some(9_002);
        t.rate_per_min = 42.0;
        t.error = None;
        t.loading = false;
    }

    fn window(name: &str, used: f32, resets_at: Option<i64>, status: Option<&str>, reset: Option<&str>) -> QuotaWindow {
        QuotaWindow {
            name: name.into(),
            used,
            resets_at,
            status_text: status.map(str::to_owned),
            reset_label: reset.map(str::to_owned),
        }
    }

    /// `+` ok, `x` failed, anything else an unused slot.
    fn strip(pattern: &str) -> Vec<Option<bool>> {
        pattern
            .chars()
            .map(|c| match c {
                '+' => Some(true),
                'x' => Some(false),
                _ => None,
            })
            .collect()
    }

    /// Antigravity (Pro, two model groups) and Claude (Max 20x) cards, plus a low-headroom Codex
    /// card so the rail's warning badge shows.
    pub fn quotas(q: &mut QuotasState, now: i64) {
        let antigravity = QuotaCard {
            id: "antigravity-demo".into(),
            provider: "antigravity".into(),
            account: "demo-antigravity@example.com".into(),
            label: "demo-antigravity@example.com".into(),
            filename: "antigravity-demo-antigravity@example.com.json".into(),
            plan: Some("Pro".into()),
            file_size: Some("2.1 KB".into()),
            modified_at: Some("11/28 14:02".into()),
            success_count: 1_284,
            failure_count: 9,
            recent_requests: strip("++++++++x+++++++++++"),
            models: vec![
                "gemini-3-pro-preview".into(),
                "gemini-3-flash".into(),
                "claude-sonnet-4-5".into(),
                "gpt-oss-120b".into(),
            ],
            groups: vec![
                QuotaWindowGroup {
                    heading: Some("GEMINI MODELS".into()),
                    windows: vec![
                        window(
                            "Gemini 3 Pro",
                            0.09,
                            Some(now + 3 * HOUR + 45 * 60),
                            Some("91% remaining"),
                            Some("Refreshes in 3h 45m"),
                        ),
                        window("Gemini 3 Flash", 0.02, Some(now + 3 * HOUR + 45 * 60), Some("98%"), Some("Refreshes in 3h 45m")),
                    ],
                },
                QuotaWindowGroup {
                    heading: Some("CLAUDE AND GPT MODELS".into()),
                    windows: vec![
                        window(
                            "Claude Sonnet 4.5",
                            0.34,
                            Some(now + HOUR + 12 * 60),
                            Some("66% remaining"),
                            Some("Refreshes in 1h 12m"),
                        ),
                        window("GPT-OSS 120B", 0.0, None, Some("Quota available"), None),
                    ],
                },
            ],
            ..QuotaCard::default()
        };
        let claude = QuotaCard {
            id: "claude-demo".into(),
            provider: "claude".into(),
            account: "demo-claude@example.com".into(),
            label: "demo-claude@example.com".into(),
            filename: "claude-demo-claude@example.com.json".into(),
            plan: Some("Max 20x".into()),
            extra_usage_status: Some("Not enabled".into()),
            extra_usage_detail: Some("Extra usage is off for this account".into()),
            file_size: Some("1.4 KB".into()),
            modified_at: Some("11/29 08:41".into()),
            success_count: 3_912,
            failure_count: 27,
            recent_requests: strip("+++++x++++++++x+++++"),
            models: vec!["claude-opus-4-1".into(), "claude-sonnet-4-5".into(), "claude-haiku-4-5".into()],
            windows: vec![
                window("Weekly limit", 0.62, Some(now + 26 * HOUR), Some("38% remaining"), Some("11/30, 23:59 · in 1 day")),
                window(
                    "Weekly Fable 5 limit",
                    0.81,
                    Some(now + 26 * HOUR),
                    Some("19% remaining"),
                    Some("11/30, 23:59 · in 1 day"),
                ),
            ],
            ..QuotaCard::default()
        };
        let codex = QuotaCard {
            id: "codex-demo".into(),
            provider: "codex".into(),
            account: "demo-codex@example.com".into(),
            label: "demo-codex@example.com".into(),
            filename: "codex-demo-codex@example.com.json".into(),
            plan: Some("Plus".into()),
            file_size: Some("1.9 KB".into()),
            modified_at: Some("11/27 19:15".into()),
            success_count: 842,
            failure_count: 31,
            recent_requests: strip("+++x++x+++xx+++....."),
            models: vec!["gpt-5.1".into(), "gpt-5.1-codex".into()],
            windows: vec![
                window("5-hour limit", 0.91, Some(now + 2 * HOUR + 10 * 60), Some("9% remaining"), Some("Refreshes in 2h 10m")),
                window(
                    "Weekly limit",
                    0.47,
                    Some(now + 4 * 24 * HOUR),
                    Some("53% remaining"),
                    Some("12/03, 09:00 · in 4 days"),
                ),
            ],
            ..QuotaCard::default()
        };
        q.timeline = vec![
            ResetEvent { card_id: "codex-demo".into(), window: "5-hour limit".into(), at: now + 2 * HOUR + 10 * 60 },
            ResetEvent { card_id: "antigravity-demo".into(), window: "Gemini 3 Pro".into(), at: now + 3 * HOUR + 45 * 60 },
            ResetEvent { card_id: "claude-demo".into(), window: "Weekly limit".into(), at: now + 26 * HOUR },
        ];
        q.cards = vec![antigravity, claude, codex];
        q.updated_at = Some(now);
        q.loading = false;
        q.error = None;
    }

    fn member(id: &str, label: &str, weight: u32, enabled: bool) -> PoolMember {
        PoolMember { credential_id: id.into(), label: label.into(), weight, enabled }
    }

    /// A weighted Claude pool, a Codex pair, a Gemini primary/failover pool, aliases and
    /// exclusions.
    pub fn routing(r: &mut RoutingState) {
        r.strategy = Strategy::WeightedRoundRobin;
        r.pools = vec![
            Pool {
                name: "Claude".into(),
                provider: "claude".into(),
                members: vec![
                    member("claude-demo", "demo-claude@example.com", 3, true),
                    member("claude-team-demo", "demo-claude-team@example.com", 2, true),
                    member("claude-api-key-1", "Anthropic API key ••••a1f0", 1, false),
                ],
            },
            Pool {
                name: "Codex".into(),
                provider: "codex".into(),
                members: vec![
                    member("codex-demo", "demo-codex@example.com", 2, true),
                    member("codex-api-key-1", "OpenAI API key ••••77c2", 1, true),
                ],
            },
            Pool {
                name: "Gemini · failover".into(),
                provider: "antigravity".into(),
                members: vec![
                    member("antigravity-demo", "demo-antigravity@example.com (primary)", 10, true),
                    member("gemini-api-key-1", "Gemini API key ••••3be9 (failover)", 1, true),
                ],
            },
        ];
        r.aliases = vec![
            ModelAlias { from: "sonnet".into(), to: "claude-sonnet-4-5".into(), provider: "claude".into() },
            ModelAlias { from: "codex".into(), to: "gpt-5.1-codex".into(), provider: "codex".into() },
            ModelAlias { from: "gemini-pro".into(), to: "gemini-3-pro-preview".into(), provider: "antigravity".into() },
        ];
        r.exclusions = vec![
            Exclusion { scope: "claude-api-key-1".into(), pattern: "claude-opus-*".into() },
            Exclusion { scope: "antigravity".into(), pattern: "*-preview-exp".into() },
        ];
        r.selected_pool = Some(0);
        r.dirty = false;
        r.apply = ApplyStatus::Idle;
        r.loading = false;
        r.error = None;
    }

    fn provider(id: &str, brand: &str, label: &str, method: AuthMethod, disabled: bool, status: Tone, detail: &str) -> ProviderSummary {
        ProviderSummary {
            id: id.into(),
            brand: brand.into(),
            label: label.into(),
            method,
            disabled,
            status,
            detail: detail.into(),
        }
    }

    fn model(id: &str, owned_by: &str, provider: &str) -> ModelEntry {
        ModelEntry { id: id.into(), owned_by: owned_by.into(), provider: provider.into() }
    }

    /// Sample runtime config (keys are placeholders, the secret is redacted).
    pub const DEMO_CONFIG_YAML: &str = "\
config-version: 8
server:
  host: \"\"
  port: 8317
management:
  allow-remote: false
  secret-key: \"<redacted>\"
access:
  api-keys:
    - \"sk-demo-proxy-key-0001\"
    - \"sk-demo-proxy-key-0002\"
    - \"sk-demo-proxy-key-ci-0003\"
routing:
  strategy: \"weighted-round-robin\"
  force-model-prefix: false
  retry:
    request-retry: 3
requests:
  proxy-url: \"\"
oauth:
  auth-dir: \"~/.cli-proxy-api\"
observability:
  logs:
    debug: false
    logging-to-file: false
    request-log: true
";

    /// Six providers, placeholder proxy keys, a sample config, 12 models and 2 plugins.
    pub fn settings(st: &mut SettingsState) {
        st.providers = vec![
            provider("claude-demo", "claude", "demo-claude@example.com", AuthMethod::OAuth, false, Tone::Ok, "Max 20x · 38% weekly left"),
            provider("codex-demo", "codex", "demo-codex@example.com", AuthMethod::OAuth, false, Tone::Warn, "Plus · 9% of 5-hour window left"),
            provider(
                "antigravity-demo",
                "antigravity",
                "demo-antigravity@example.com",
                AuthMethod::AuthFile,
                false,
                Tone::Ok,
                "Pro · Gemini + Claude/GPT",
            ),
            provider("gemini-api-key-1", "gemini", "Gemini API key ••••3be9", AuthMethod::ApiKey, false, Tone::Ok, "generativelanguage.googleapis.com"),
            provider("kimi-api-key-1", "kimi", "Kimi API key ••••0c41", AuthMethod::ApiKey, false, Tone::Err, "Last request failed: upstream 500"),
            provider(
                "openrouter-compat",
                "openaiCompatibility",
                "OpenRouter (OpenAI-compatible)",
                AuthMethod::ApiKey,
                true,
                Tone::Neutral,
                "Disabled · openrouter.ai/api/v1",
            ),
        ];
        st.proxy_keys = vec!["sk-demo-proxy-key-0001".into(), "sk-demo-proxy-key-0002".into(), "sk-demo-proxy-key-ci-0003".into()];
        st.config_yaml = rune::TextEdit::new(DEMO_CONFIG_YAML);
        st.config_saved = DEMO_CONFIG_YAML.to_owned();
        st.request_log = true;
        st.request_retry = 3;
        st.models = vec![
            model("claude-opus-4-1", "anthropic", "claude"),
            model("claude-sonnet-4-5", "anthropic", "claude"),
            model("claude-haiku-4-5", "anthropic", "claude"),
            model("gpt-5.1", "openai", "codex"),
            model("gpt-5.1-codex", "openai", "codex"),
            model("gpt-5.1-codex-mini", "openai", "codex"),
            model("gemini-3-pro-preview", "google", "antigravity"),
            model("gemini-3-flash", "google", "antigravity"),
            model("gemini-2.5-pro", "google", "gemini"),
            model("gpt-oss-120b", "openai", "antigravity"),
            model("kimi-k2", "moonshot", "kimi"),
            model("deepseek-v3.2", "deepseek", "openaiCompatibility"),
        ];
        st.plugins = vec![
            PluginInfo {
                id: "usage-exporter".into(),
                name: "Usage Exporter".into(),
                version: "1.2.0".into(),
                enabled: true,
                trusted: true,
            },
            PluginInfo {
                id: "prompt-guard".into(),
                name: "Prompt Guard".into(),
                version: "0.4.1".into(),
                enabled: false,
                trusted: false,
            },
        ];
        st.loading = false;
        st.error = None;
    }
}

/// The app description shared by native, web and headless tests.
pub fn spec() -> AppSpec<AppState> {
    AppSpec {
        min_size: Some((720.0, 480.0)),
        scenes: SCENES,
        on_key: Some(shell::on_key),
        poll: Some(shell::poll),
        ..AppSpec::new("CLI Proxy API Management Center", WINDOW_SIZE, AppState::default, shell::view)
    }
}

/// Builds the app with its handle in state (async results land through it).
pub fn app() -> App<AppState> {
    let app = App::new(spec());
    let handle = app.handle();
    let app = app.init(move || {
        let mut s = AppState::new(Some(handle));
        // A remembered session (web `localStorage`) prefills the form and reconnects.
        views::login::restore(&mut s);
        s
    });
    #[cfg(target_arch = "wasm32")]
    let app = web::configure(app);
    app
}

/// Entry point: `main` natively, `#[wasm_bindgen(start)]` on the web.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(start))]
pub fn start() {
    #[cfg(target_arch = "wasm32")]
    console_error_panic_hook::set_once();
    app().run();
}

#[cfg(target_arch = "wasm32")]
mod web {
    use rune::App;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;

    use crate::state::{AppState, hash};

    /// Web-only wiring: follow `hashchange` (Back/Forward, pasted links) into `AppState::route`,
    /// and tell the page when Rune gives up on the GPU.
    pub fn configure(app: App<AppState>) -> App<AppState> {
        let handle = app.handle();
        if let Some(window) = web_sys::window() {
            let on_hash = Closure::<dyn FnMut()>::new(move || {
                if let Some(route) = hash::read() {
                    handle.update_if(move |s, _| {
                        if s.route == route {
                            return false;
                        }
                        // `navigate` applies plugin gating; the hash already matches, so it does
                        // not push another history entry.
                        s.navigate(route);
                        crate::shell::ensure_route_loaded(s);
                        true
                    });
                }
            });
            window.set_onhashchange(Some(on_hash.as_ref().unchecked_ref()));
            on_hash.forget();
        }
        app.on_gpu_fallback(|fallback| {
            web_sys::console::warn_1(&format!("CPAMC: GPU fallback: {fallback:?}").into());
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Env;

    fn runtime(scene: &str) -> rune::Runtime<AppState> {
        let mut rt = app().headless_runtime(WINDOW_SIZE, Env { system_dark: true, scale: 1.0 });
        let apply = SCENES.iter().find(|(name, _)| *name == scene).map(|(_, f)| *f).unwrap_or(|_| {});
        rt.update(|s, _| apply(s));
        rt.frame(0.0);
        rt
    }

    #[test]
    fn rail_navigates_between_views() {
        let mut rt = runtime("usage");
        assert!(rt.find("nav-usage").is_some(), "rail shows Usage");
        let (x, y) = rt.find("nav-traffic").expect("rail shows Traffic");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.route, Route::Traffic);
        assert!(rt.find("traffic").is_some(), "traffic page mounted");
    }

    #[test]
    fn login_shows_when_disconnected() {
        let rt = runtime("login");
        assert!(rt.find("login-card").is_some());
        assert!(rt.find("rail").is_none());
    }

    #[test]
    fn collapse_toggles_the_rail() {
        let mut rt = runtime("usage");
        let (x, y) = rt.find("rail-collapse").expect("collapse button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.rail_collapsed);
    }

    #[test]
    fn brand_tile_replaces_placeholder_mark() {
        let rt = runtime("usage");
        assert!(rt.find("rail-brand-tile").is_some(), "rail shows the Cobalt Matrix tile");
        let rt = runtime("about");
        assert!(rt.find("rail-brand-tile").is_some() && rt.find("about-brand-tile").is_some(), "rail + About tiles coexist");
        assert!(rt.find("about-body").is_some(), "About content keeps a non-colliding key");
        let rt = runtime("login");
        assert!(rt.find("login-brand-tile").is_some(), "login shows the Cobalt Matrix tile");
    }

    #[test]
    fn scenes_never_carry_a_ui_handle() {
        // Snapshot scenes must not start live requests (Traffic poll, route loaders).
        let rt = runtime("traffic");
        assert!(rt.state.handle.is_none());
        assert!(!rt.state.traffic.loading);
    }

    /// Serves one canned HTTP response on a local port and returns its base URL.
    fn one_shot_server(response: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn unauthorized_event_logs_out_with_toast() {
        let base = one_shot_server(
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 23\r\nConnection: close\r\n\r\n{\"error\":\"invalid_key\"}",
        );
        let mut rt = runtime("usage");
        rt.update(|s, _| s.session.client.set_config(&base, "demo-key", None));
        let client = rt.state.session.client.clone();
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(client.get_json("/config"));
        assert_eq!(result.unwrap_err().status(), Some(401));
        assert!(shell::apply_client_events(&mut rt.state));
        assert!(!rt.state.session.connected(), "401 logs out");
        assert!(rt.state.toasts.iter().any(|t| t.text.contains("Session expired")));
    }

    #[test]
    fn plugin_support_loss_leaves_plugins_tab() {
        let base = one_shot_server(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-CPA-Version: 8.4.1\r\nX-CPA-Support-Plugin: false\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        );
        let mut rt = runtime("usage");
        rt.update(|s, _| {
            s.session.client.set_config(&base, "demo-key", None);
            s.open_settings(SettingsTab::Plugins);
        });
        let client = rt.state.session.client.clone();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(client.get_json("/config"))
            .expect("200");
        assert!(shell::apply_client_events(&mut rt.state));
        assert!(!rt.state.session.plugins_supported);
        assert_eq!(rt.state.route, Route::Settings(SettingsTab::Providers));
        assert_eq!(rt.state.session.server_version.as_deref(), Some("8.4.1"));
    }

    #[test]
    fn scenes_are_redacted() {
        let mut s = AppState::default();
        demo::populate(&mut s);
        for card in &s.quotas.cards {
            assert!(card.account.ends_with("@example.com"), "{}", card.account);
        }
        for e in s.traffic.entries.iter() {
            assert!(e.account.ends_with("@example.com"), "{}", e.account);
        }
        assert_eq!(s.usage.series.len(), 12);
        assert_eq!(s.usage.rows.len(), 4);
        assert_eq!(s.traffic.entries.len(), 8);
        assert_eq!(s.settings.providers.len(), 6);
        assert_eq!(s.settings.models.len(), 12);
        assert_eq!(s.settings.plugins.len(), 2);
    }

    #[test]
    fn status_pill_opens_about() {
        let mut rt = runtime("usage");
        let (x, y) = rt.find("rail-status").expect("status pill");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.about_open);
        assert!(rt.find("about-content").is_some());
    }
}
