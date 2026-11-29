//! The connect screen shown while disconnected: management API base URL, management key,
//! remember toggle.
//!
//! Connecting is real and v8-only: `Connect` → [`Session::begin_connect`] (new revision, client
//! re-pinned) → `ApiClient::verify_login` (`GET /v8/management/config`) on a background task →
//! [`AppState::finish_connect`], which drops answers from a superseded attempt. A v8 404 runs the
//! one sanctioned v0 probe inside `verify_login`, and only to explain the failure
//! ([`ApiError::LegacyBackend`]); it never logs in or supplies data.
//!
//! [`Session::begin_connect`]: crate::state::Session::begin_connect

use rune::{Cx, El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Field, Switch, TextInput};

use crate::api::{ApiError, ClientEvent};
use crate::state::{AppState, ConnStatus, ConnectInfo, spawn_task};
use crate::theme::{self, Theme, Tone, icons, metrics, ty};

/// Optional override for the connect implementation (tests / alternative transports). When unset,
/// [`connect`] runs the real `/v8/management` login.
pub static CONNECT_HOOK: std::sync::OnceLock<fn(&mut AppState, u64, &mut Tx)> = std::sync::OnceLock::new();

/// The `Connect` action (button, Enter in either field).
pub fn connect(s: &mut AppState, tx: &mut Tx) {
    if s.session.status == ConnStatus::Connecting {
        return;
    }
    if s.session.login.base_url.text.trim().is_empty() {
        s.session.login.error = Some("Enter the management API base URL".to_owned());
        return;
    }
    if s.session.login.management_key.text.trim().is_empty() {
        s.session.login.error = Some("Enter the management key".to_owned());
        return;
    }
    match CONNECT_HOOK.get() {
        Some(hook) => {
            let revision = s.session.begin_connect();
            hook(s, revision, tx);
        }
        None => start_connect(s),
    }
}

/// Starts a real connection attempt from the login form's values.
pub fn start_connect(s: &mut AppState) {
    let revision = s.session.begin_connect();
    let Some(handle) = s.handle.clone() else {
        s.finish_connect(revision, Err("The app has no UI handle, so it can't run network requests here".to_owned()));
        return;
    };
    let client = s.session.client.clone();
    let base_url = s.session.base_url.clone();
    spawn_task(async move {
        let result = client.verify_login().await;
        handle.update_if(move |s: &mut AppState, _tx: &mut Tx| {
            if !s.session.is_current(revision) {
                return false;
            }
            match result {
                Ok(meta) => {
                    // Events queued by this attempt: keep version / plugin news, drop nothing else
                    // (a 401 can't precede a successful verify on the same revision).
                    let mut info = ConnectInfo {
                        server_version: meta.version,
                        server_build_date: meta.build_date,
                        plugins_supported: meta.supports_plugin == Some(true),
                    };
                    for event in s.session.client.drain_events() {
                        match event {
                            ClientEvent::ServerVersionUpdate { version, build_date } => {
                                info.server_version = version.or(info.server_version);
                                info.server_build_date = build_date.or(info.server_build_date);
                            }
                            ClientEvent::PluginSupportUpdate { supports_plugin } => info.plugins_supported = supports_plugin,
                            ClientEvent::Unauthorized => {}
                        }
                    }
                    let remember = s.session.login.remember;
                    let key = s.session.management_key.clone();
                    s.finish_connect(revision, Ok(info));
                    if remember {
                        saved::store(&base_url, &key);
                    } else {
                        saved::clear();
                    }
                    // Land on the route the user asked for (hash link or the default) and load it.
                    let route = s.route;
                    s.navigate(route);
                    crate::shell::ensure_route_loaded(s);
                }
                Err(error) => {
                    // A rejected login must not later read as "session expired".
                    let _ = s.session.client.drain_events();
                    if error.is_unauthorized() {
                        // A remembered key that the server rejects must not auto-retry on the
                        // next reload: repeated 401s get the client IP banned by CLIProxyAPI.
                        saved::forget_key();
                    }
                    s.finish_connect(revision, Err(describe_error(&error, &base_url)));
                }
            }
            true
        });
    });
}

/// User-facing text for a failed login.
pub fn describe_error(error: &ApiError, base_url: &str) -> String {
    match error {
        ApiError::LegacyBackend => {
            "Outdated v0 backend detected — upgrade CLIProxyAPI to v8 to use this Management Center.".to_owned()
        }
        ApiError::Http { status: 401, .. } | ApiError::Http { status: 403, .. } => {
            "Management key rejected. Check the key and that remote management is enabled.".to_owned()
        }
        ApiError::Http { status: 404, .. } => {
            format!("No v8 Management API at {base_url}/v8/management (404).")
        }
        ApiError::Http { status, message, .. } => format!("Server answered {status}: {message}"),
        ApiError::Network(detail) => format!("Can't reach {base_url}: {detail}"),
        ApiError::NotConfigured => "Enter the management API base URL".to_owned(),
        other => other.to_string(),
    }
}

/// Logs out and forgets any remembered session on this device.
pub fn sign_out(s: &mut AppState) {
    s.logout();
    saved::clear();
}

/// The management key was rejected mid-session (401): log out, keep the remembered host.
pub fn session_expired(s: &mut AppState) {
    s.logout();
    saved::forget_key();
}

/// Fills the login form from a remembered session and, when a key was remembered, reconnects.
/// Called once at startup by `lib::app()`.
pub fn restore(s: &mut AppState) {
    let Some(entry) = saved::load() else {
        return;
    };
    if !entry.base_url.is_empty() {
        s.session.login.base_url = rune::TextEdit::new(&entry.base_url);
    }
    if let Some(key) = entry.management_key.filter(|k| !k.is_empty()) {
        s.session.login.management_key = rune::TextEdit::new(&key);
        s.session.login.remember = true;
        start_connect(s);
    }
}

/// Remembered session (`localStorage` on the web; nothing is persisted natively).
///
/// The key is base64-wrapped only to keep it out of casual view: like the React app's
/// `secureStorage`, this is obfuscation, not encryption or a security boundary.
pub mod saved {
    /// What a previous session left behind.
    #[derive(Clone, Default, PartialEq, Eq)]
    pub struct Saved {
        pub base_url: String,
        pub management_key: Option<String>,
    }

    /// Redacted: the key never reaches logs or panic messages.
    impl std::fmt::Debug for Saved {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Saved")
                .field("base_url", &self.base_url)
                .field("management_key", &self.management_key.as_ref().map(|_| "<redacted>"))
                .finish()
        }
    }

    #[cfg(target_arch = "wasm32")]
    const STORAGE_KEY: &str = "cpamc.rune.session";

    #[cfg(target_arch = "wasm32")]
    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok().flatten()
    }

    /// The remembered session, if any.
    pub fn load() -> Option<Saved> {
        #[cfg(target_arch = "wasm32")]
        {
            use base64::Engine;
            let raw = storage()?.get_item(STORAGE_KEY).ok().flatten()?;
            let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
            let base_url = value.get("baseUrl").and_then(|v| v.as_str()).unwrap_or("").trim().to_owned();
            let management_key = value
                .get("key")
                .and_then(|v| v.as_str())
                .and_then(|k| base64::engine::general_purpose::STANDARD.decode(k).ok())
                .and_then(|bytes| String::from_utf8(bytes).ok());
            Some(Saved { base_url, management_key })
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            None
        }
    }

    /// Remembers base URL and key (only called when "Remember" is on).
    pub fn store(base_url: &str, management_key: &str) {
        #[cfg(target_arch = "wasm32")]
        if let Some(storage) = storage() {
            use base64::Engine;
            let value = serde_json::json!({
                "baseUrl": base_url,
                "key": base64::engine::general_purpose::STANDARD.encode(management_key.as_bytes()),
            });
            let _ = storage.set_item(STORAGE_KEY, &value.to_string());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (base_url, management_key);
    }

    /// Forgets the remembered key but keeps the base URL (the key stopped working).
    pub fn forget_key() {
        match load() {
            Some(entry) if !entry.base_url.is_empty() => {
                #[cfg(target_arch = "wasm32")]
                if let Some(storage) = storage() {
                    let value = serde_json::json!({ "baseUrl": entry.base_url });
                    let _ = storage.set_item(STORAGE_KEY, &value.to_string());
                }
                #[cfg(not(target_arch = "wasm32"))]
                let _ = entry;
            }
            _ => clear(),
        }
    }

    /// Forgets the remembered session.
    pub fn clear() {
        #[cfg(target_arch = "wasm32")]
        if let Some(storage) = storage() {
            let _ = storage.remove_item(STORAGE_KEY);
        }
    }
}

pub fn view(s: &AppState, _cx: &mut Cx<AppState>, t: &Theme, _layer: &mut Vec<El>) -> El {
    let p = &t.p;
    let login = &s.session.login;
    let busy = s.session.status == ConnStatus::Connecting;

    let url = Field::new()
        .label("Management API")
        .control(
            TextInput::new(&login.base_url)
                .label("Management API base URL")
                .placeholder("http://localhost:8317")
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.session.login.base_url)
                .on_change(|s: &mut AppState, _: &mut Tx| s.session.login.error = None)
                .on_submit(connect)
                .build(&t.k)
                .key("login-url"),
        )
        .build(&t.k);
    // Secure field throughout; revealing only changes what is drawn (no copy, IME or a11y text).
    let key_input = TextInput::new(&login.management_key)
        .label("Management key")
        .placeholder("Management key")
        .width(None)
        .invalid(login.error.is_some())
        .secure()
        .revealed(login.reveal_key)
        .trailing(reveal_toggle(t, login.reveal_key))
        .on_edit(|s: &mut AppState| &mut s.session.login.management_key)
        .on_change(|s: &mut AppState, _: &mut Tx| s.session.login.error = None)
        .on_submit(connect);
    let key = Field::new()
        .label("Management key")
        .control(key_input.build(&t.k).key("login-key"))
        .suffix("Sent as a bearer token to /v8/management.")
        .build(&t.k);
    let remember = Switch::new(login.remember)
        .label("Remember on this device")
        .on_toggle(|s: &mut AppState| s.session.login.remember = !s.session.login.remember)
        .build(&t.k)
        .key("login-remember");
    let submit = Button::new(if busy { "Connecting…" } else { "Connect" })
        .variant(ButtonVariant::Contrast)
        .disabled(busy)
        .on_press_tx(connect)
        .build(&t.k)
        .key("login-connect");

    // Error banner: what went wrong, in words (legacy backend, rejected key, unreachable host).
    let error = login.error.clone().map(|message| {
        let tone = p.tone(Tone::Err);
        row()
            .key("login-error")
            .role("alert")
            .live_region(rune::LiveRegion::Assertive)
            .w_full()
            .padding(10.0)
            .gap(10.0)
            .radius(metrics::CONTROL_RADIUS)
            .fill(tone.bg)
            .border(metrics::BORDER, tone.border)
            .child(rune::el().mt(4.0).size(7.0, 7.0).radius(3.5).fill(tone.fg).a11y_hidden())
            .child(text(message).font(ty::SMALL).color(p.text).grow(1.0).wrap())
    });

    let header = col()
        .key("login-brand")
        .w_full()
        .gap(14.0)
        .items_center()
        .child(theme::brand_tile_keyed(52.0, "login-brand"))
        .child(
            col()
                .gap(3.0)
                .items_center()
                .child(text("CLI Proxy API").font(ty::PAGE_TITLE).color(p.text).role("heading").level(1))
                .child(text("Management Center").font(ty::SMALL).color(p.text_muted)),
        );

    let footer = row()
        .key("login-footer")
        .w_full()
        .gap(6.0)
        .justify_center()
        .center_y()
        .child(rune::icon(&icons::BRAND_MARK, 12.0).color(p.text_faint))
        .child(text(if cfg!(target_arch = "wasm32") {
            "Management API v8 · Rune WebGPU"
        } else {
            "Management API v8 · Rune wgpu"
        }).font(ty::CAPTION).color(p.text_faint))
        .a11y_hidden();

    let mut panel = col()
        .key("login-card")
        .role("form")
        .label("Connect to CLI Proxy API")
        .w(400.0)
        .padding(28.0)
        .gap(18.0)
        .radius(14.0)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .shadow(16.0, 48.0, p.shadow)
        .child(header)
        .child(url)
        .child(key)
        .child(remember);
    if let Some(error) = error {
        panel = panel.child(error);
    }
    panel = panel.child(submit).child(footer);

    col().key("login").w_full().h_full().center().fill(p.page).child(panel)
}

/// The Show / Hide accessory inside the management key field.
fn reveal_toggle(t: &Theme, revealed: bool) -> El {
    let p = &t.p;
    let (glyph, word, label) = if revealed {
        (&icons::EYE_OFF, "Hide", "Hide management key")
    } else {
        (&icons::EYE, "Show", "Show management key")
    };
    row()
        .key("login-key-reveal")
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .h(24.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(5.0)
        .hover(p.hover)
        .press(p.press)
        .on_press(|s: &mut AppState| s.session.login.reveal_key = !s.session.login.reveal_key)
        .child(rune::icon(glyph, 14.0).color(p.text_muted))
        .child(text(word).font(ty::LABEL).color(p.text_muted))
}

#[cfg(test)]
mod tests {
    use super::saved::Saved;

    #[test]
    fn saved_debug_redacts_the_key() {
        let entry = Saved { base_url: "http://localhost:8317".into(), management_key: Some("super-secret".into()) };
        let shown = format!("{entry:?}");
        assert!(!shown.contains("super-secret"), "{shown}");
        assert!(shown.contains("<redacted>") && shown.contains("localhost:8317"));
    }
}
