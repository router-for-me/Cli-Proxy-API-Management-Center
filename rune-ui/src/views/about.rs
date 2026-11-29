//! The floating About popover, anchored to the rail's `v8.4 · Live` pill. It replaces the old
//! Management Center Info page: brand + connection badge, host / backend / engine / models,
//! theme switch, and the Check updates · Docs · Disconnect actions.

use rune::{El, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Placement, Popover, SegmentedControl};

use crate::state::{AppState, spawn_task};
use crate::theme::{self, Theme, ThemeMode, Tone, icons, ty};
use crate::views;

/// Where "Docs / GitHub" points.
pub const DOCS_URL: &str = "https://github.com/router-for-me/CLIProxyAPI";

/// UI version baked in at build time (`CPAMC_UI_VERSION`, else the crate version).
pub fn ui_version() -> &'static str {
    option_env!("CPAMC_UI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// The rendering engine this build runs on.
pub fn web_engine() -> &'static str {
    if cfg!(target_arch = "wasm32") { "Rune WASM · WebGPU" } else { "Rune Native · wgpu" }
}

/// Wraps `trigger` (the status pill) in the About popover; content goes to `layer` while open.
pub fn popover(trigger: El, s: &AppState, t: &Theme, layer: &mut Vec<El>) -> El {
    Popover::new("about")
        .trigger(trigger)
        .open(s.about_open)
        .placement(Placement::TopStart)
        .gutter(8.0)
        .label("About this server")
        .child(content(s, t))
        .on_close(|s: &mut AppState| s.about_open = false)
        .build(&t.k, layer)
}

fn line(t: &Theme, key: &'static str, label: &str, value: String) -> El {
    row()
        .key(key)
        .w_full()
        .h(22.0)
        .gap(12.0)
        .center_y()
        .child(text(label.to_owned()).font(ty::SMALL).color(t.p.text_muted).w(92.0))
        .child(text(value).font(ty::MONO_SMALL).color(t.p.text).grow(1.0).min_w(0.0).truncate_middle())
}

/// `v8.4.0 · 2026-11-20`, or what is known of it.
fn backend_label(s: &AppState) -> String {
    let se = &s.session;
    match (&se.server_version, &se.server_build_date) {
        (Some(v), Some(d)) => format!("v{} · {d}", v.trim_start_matches('v')),
        (Some(v), None) => format!("v{}", v.trim_start_matches('v')),
        (None, Some(d)) => format!("build {d}"),
        (None, None) => "unknown".to_owned(),
    }
}

/// Starts `GET /v8/management/server/latest-version` and lands the answer in
/// `settings.version_check`.
pub fn check_updates(s: &mut AppState) {
    if s.settings.checking_version || !s.session.connected() {
        return;
    }
    let Some(handle) = s.handle.clone() else {
        s.settings.version_check = Some("Update check unavailable here".to_owned());
        return;
    };
    s.settings.checking_version = true;
    let revision = s.session.revision;
    let client = s.session.client.clone();
    spawn_task(async move {
        let result = crate::api::config::check_latest_version(&client).await;
        handle.update_if(move |s: &mut AppState, _: &mut Tx| {
            if !s.session.is_current(revision) {
                return false;
            }
            s.settings.checking_version = false;
            let message = match result {
                Ok(info) => {
                    let latest = info.latest_version.clone().map(|v| format!("v{}", v.trim_start_matches('v')));
                    match (info.update_available, latest) {
                        (Some(true), Some(v)) => format!("Update available: {v}"),
                        (Some(true), None) => "Update available".to_owned(),
                        (_, Some(v)) => format!("Up to date ({v})"),
                        (_, None) => "Up to date".to_owned(),
                    }
                }
                Err(e) if e.is_stale() => return false,
                Err(e) => format!("Update check failed: {e}"),
            };
            let tone = if message.starts_with("Update available") {
                Tone::Info
            } else if message.starts_with("Update check failed") {
                Tone::Err
            } else {
                Tone::Ok
            };
            s.toast(tone, message.clone());
            s.settings.version_check = Some(message);
            true
        });
    });
}

fn open_docs(s: &mut AppState, tx: &mut Tx) {
    if cfg!(target_arch = "wasm32") {
        if tx.open_url(DOCS_URL).is_err() {
            tx.copy(DOCS_URL);
            s.toast(Tone::Info, "Docs link copied to the clipboard");
        }
    } else {
        tx.copy(DOCS_URL);
        s.toast(Tone::Info, "Docs link copied to the clipboard");
    }
}

pub fn content(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let se = &s.session;
    let modes = ThemeMode::ALL.map(ThemeMode::label);
    let mode_index = ThemeMode::ALL.iter().position(|m| *m == s.theme_mode);
    let (status_label, status_tone) = if se.connected() { ("Connected", Tone::Ok) } else { ("Offline", Tone::Err) };

    let header = row()
        .key("about-header")
        .w_full()
        .gap(12.0)
        .center_y()
        .child(theme::brand_tile_keyed(34.0, "about-brand"))
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(text("CLI Proxy API").font(ty::TITLE).color(p.text).truncate())
                        .child(spacer())
                        .child(views::badge(t, status_label, status_tone).key("about-status")),
                )
                .child(text(if cfg!(target_arch = "wasm32") { "Management Center · WebGPU" } else { "Management Center · wgpu" }).font(ty::CAPTION).color(p.text_faint).truncate()),
        );

    let mut details = col()
        .key("about-details")
        .w_full()
        .gap(2.0)
        .child(line(t, "about-host", "Host", if se.base_url.is_empty() { "—".into() } else { se.base_url.clone() }))
        .child(line(t, "about-backend", "Backend API", backend_label(s)))
        .child(line(t, "about-engine", "Web Engine", web_engine().to_owned()))
        .child(line(t, "about-models", "Models Loaded", s.settings.models.len().to_string()))
        .child(line(t, "about-ui", "UI build", format!("v{}", ui_version())));
    if let Some(check) = &s.settings.version_check {
        let tone = if check.starts_with("Update available") {
            p.info.fg
        } else if check.starts_with("Update check failed") {
            p.err.fg
        } else {
            p.ok.fg
        };
        details = details.child(
            text(check.clone()).font(ty::CAPTION).color(tone).pt(4.0).wrap().key("about-version-check"),
        );
    }

    let actions = row()
        .key("about-actions")
        .w_full()
        .gap(6.0)
        .child(
            Button::new(if s.settings.checking_version { "Checking…" } else { "Check updates" })
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Outline)
                .disabled(s.settings.checking_version || !se.connected())
                .on_press(check_updates)
                .build(&t.k)
                .key("about-check-updates")
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            Button::new("Docs / GitHub")
                .variant(ButtonVariant::Ghost)
                .help(DOCS_URL)
                .on_press_tx(open_docs)
                .build(&t.k)
                .key("about-docs")
                .grow(1.0)
                .min_w(0.0),
        );

    col()
        .key("about-body")
        // Popover surfaces clamp to 320 pt with 12 pt padding.
        .w(292.0)
        .gap(12.0)
        .child(header)
        .child(rune::hairline(p.divider))
        .child(details)
        .child(
            SegmentedControl::new(&modes, mode_index)
                .label("Theme")
                .width(None)
                .on_pick(|s: &mut AppState, i, _: &mut Tx| s.theme_mode = ThemeMode::ALL[i.min(2)])
                .build(&t.k)
                .key("about-theme"),
        )
        .child(actions)
        .child(rune::hairline(p.divider))
        .child(
            Button::new("Disconnect")
                .icon(&icons::LOGOUT)
                .variant(ButtonVariant::Danger)
                .on_press(views::login::sign_out)
                .build(&t.k)
                .key("about-logout"),
        )
}
