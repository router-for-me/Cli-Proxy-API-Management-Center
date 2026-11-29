//! The app shell: the collapsible navigation rail, the main canvas that dispatches to the active
//! view, and the window-level overlays (About popover, ⌘K quick actions, toasts).
//!
//! Rail layout (expanded / collapsed):
//!
//! ```text
//! ┌──────────────────────┐   ┌──────┐
//! │ ▣ CPAMC              │   │  ▣   │
//! │   rune · WebGPU      │   │      │
//! │ ⌕ Jump / Add…   ⌘K   │   │  ⌕   │
//! │ PROXY DATA           │   │      │
//! │ ▮ Usage              │   │  ▮   │
//! │   Traffic      12/m  │   │  •   │
//! │   Quotas         ⚠2  │   │  •   │
//! │   Routing            │   │      │
//! │          …           │   │  …   │
//! │   Settings        7  │   │  ⚙   │
//! │ ● v8.4 · Live    [⇤] │   │  ●   │
//! └──────────────────────┘   │ [⇥]  │
//!                            └──────┘
//! ```

use rune::{Current, Cx, El, Key, KeyEvent, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Dialog, TextInput};

use crate::state::{AppState, Route, SettingsTab, Toast};
use crate::api::ClientEvent;
use crate::theme::{self, Theme, ThemeMode, Tone, icons, metrics, ty};
use crate::views;

/// The root view (`AppSpec::view`).
pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let t = Theme::for_cx(s.theme_mode, cx);
    let mut layer: Vec<El> = Vec::new();

    let base = if s.session.connected() {
        let main = col()
            .key("main")
            .role("main")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .min_h(0.0)
            .fill(t.p.page)
            .child(dispatch(s, cx, &t, &mut layer));
        row().key("app").w_full().h_full().fill(t.p.page).child(rail(s, &t, &mut layer)).child(main)
    } else {
        views::login::view(s, cx, &t, &mut layer)
    };

    command_palette(s, &t, &mut layer);
    if !s.toasts.is_empty() {
        layer.push(toasts(s, &t));
    }
    rune_kit::root(base, layer)
}

/// The active view for the main canvas.
fn dispatch(s: &AppState, cx: &mut Cx<AppState>, t: &Theme, layer: &mut Vec<El>) -> El {
    match s.route {
        Route::Usage => views::usage::view(s, cx, t, layer),
        Route::Traffic => views::traffic::view(s, cx, t, layer),
        Route::Quotas => views::quotas::view(s, cx, t, layer),
        Route::Routing => views::routing::view(s, cx, t, layer),
        Route::Settings(_) => views::settings::view(s, cx, t, layer),
    }
}

// ---------------------------------------------------------------------------------------------
// Rail
// ---------------------------------------------------------------------------------------------

fn rail(s: &AppState, t: &Theme, layer: &mut Vec<El>) -> El {
    let p = &t.p;
    let collapsed = s.rail_collapsed;
    let width = if collapsed { metrics::RAIL_W_COLLAPSED } else { metrics::RAIL_W };

    let mut nav = col().key("rail-nav").role("list").label("Proxy data").w_full().gap(2.0);
    for route in Route::PRIMARY {
        let badge = match route {
            Route::Traffic if s.traffic.rate_per_min > 0.0 => {
                Some((format!("{}/m", compact_rate(s.traffic.rate_per_min)), Tone::Info))
            }
            Route::Quotas => match s.quotas.low_headroom_count() {
                0 => None,
                n => Some((format!("⚠ {n}"), Tone::Warn)),
            },
            _ => None,
        };
        nav = nav.child(nav_item(t, route, s.route == route, collapsed, badge));
    }

    let settings_badge = match s.provider_count() {
        0 => None,
        n => Some((n.to_string(), Tone::Neutral)),
    };
    let settings = nav_item(t, Route::Settings(s.settings.tab), s.route.is_settings(), collapsed, settings_badge);

    let pill = views::about::popover(status_pill(s, t, collapsed), s, t, layer);
    let toggle = collapse_button(t, collapsed);
    let footer = if collapsed {
        col().key("rail-footer").w_full().gap(6.0).items_center().child(pill).child(toggle)
    } else {
        row().key("rail-footer").w_full().gap(6.0).center_y().child(pill.grow(1.0).min_w(0.0)).child(toggle)
    };

    col()
        .key("rail")
        .role("navigation")
        .label("Main navigation")
        .w(width)
        .h_full()
        .min_h(0.0)
        .fill(p.surface)
        .border_sides([0.0, metrics::BORDER, 0.0, 0.0], p.border)
        .px(if collapsed { 8.0 } else { 10.0 })
        .py(12.0)
        .gap(6.0)
        .clip_soft(0.0)
        .child(brand(t, collapsed))
        .child(jump_button(t, collapsed))
        .child(section_label(t, "PROXY DATA", collapsed))
        .child(nav)
        .child(spacer())
        .child(rune::hairline(p.divider).mx(2.0))
        .child(settings)
        .child(footer)
}

fn compact_rate(rate: f32) -> String {
    if rate >= 1000.0 { format!("{:.1}k", rate / 1000.0) } else { format!("{}", rate.round() as u32) }
}

fn brand(t: &Theme, collapsed: bool) -> El {
    let p = &t.p;
    let mut header = row()
        .key("rail-brand")
        .role("img")
        .label("CLI Proxy API Management Center")
        .w_full()
        .h(40.0)
        .gap(10.0)
        .center_y()
        .child(theme::brand_tile_keyed(28.0, "rail-brand"));
    if collapsed {
        header = header.justify_center();
    } else {
        header = header.px(4.0).child(
            col()
                .gap(1.0)
                .min_w(0.0)
                .child(text("CPAMC").font(ty::BRAND).color(p.text))
                .child(text(if cfg!(target_arch = "wasm32") { "rune · WebGPU" } else { "rune · wgpu" }).font(ty::CAPTION).color(p.text_faint).truncate()),
        );
    }
    header
}

fn jump_button(t: &Theme, collapsed: bool) -> El {
    let p = &t.p;
    let base = row()
        .key("rail-jump")
        .role("button")
        .label("Jump or add")
        .shortcut_hint("mod+k")
        .focusable(true)
        .w_full()
        .h(32.0)
        .radius(metrics::CONTROL_RADIUS)
        .fill(p.raised)
        .border(metrics::BORDER, p.border)
        .hover(p.hover)
        .press(p.press)
        .center_y()
        .gap(8.0)
        .mb(6.0)
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| open_palette(s, tx));
    let glyph = icon(&icons::SEARCH, 14.0).color(p.text_muted);
    if collapsed {
        return base.justify_center().help("Jump / Add…  ⌘K").child(glyph);
    }
    base.px(10.0)
        .child(glyph)
        .child(text("Jump / Add…").font(ty::BODY).color(p.text_muted).grow(1.0).truncate())
        .child(keycap(t, "⌘K"))
}

fn keycap(t: &Theme, label: &str) -> El {
    let p = &t.p;
    el().px(5.0)
        .h(18.0)
        .center()
        .radius(4.0)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .child(text(label.to_owned()).font(ty::BADGE).color(p.text_faint))
        .a11y_hidden()
}

fn section_label(t: &Theme, label: &'static str, collapsed: bool) -> El {
    if collapsed {
        return rune::hairline(t.p.divider).mx(6.0).my(6.0);
    }
    text(label).font(ty::SECTION).color(t.p.text_faint).px(10.0).pt(6.0).pb(4.0).a11y_hidden()
}

fn route_icon(route: Route) -> &'static rune::Icon {
    match route {
        Route::Usage => &icons::USAGE,
        Route::Traffic => &icons::TRAFFIC,
        Route::Quotas => &icons::QUOTAS,
        Route::Routing => &icons::ROUTING,
        Route::Settings(_) => &icons::SETTINGS,
    }
}

/// One rail destination. `badge` is (text, tone); collapsed rails show it as a dot.
fn nav_item(t: &Theme, route: Route, active: bool, collapsed: bool, badge: Option<(String, Tone)>) -> El {
    let p = &t.p;
    let ink = if active { p.text } else { p.text_muted };
    let mut item = row()
        .key(format!("nav-{}", route.slug()))
        .role("link")
        .label(route.title())
        .focusable(true)
        .w_full()
        .h(metrics::NAV_ROW_H)
        .radius(metrics::CONTROL_RADIUS)
        .center_y()
        .gap(10.0)
        .fill(if active { p.overlay } else { rune::Color::TRANSPARENT })
        .hover(p.hover)
        .press(p.press)
        .on_press(move |s: &mut AppState| {
            s.navigate(route);
            ensure_route_loaded(s);
        });
    if active {
        item = item.current(Current::Page).child(
            el().key("active-bar").absolute(0.0, 9.0).size(3.0, metrics::NAV_ROW_H - 18.0).radius(1.5).fill(p.accent),
        );
    }
    let glyph = icon(route_icon(route), 16.0).color(if active { p.accent_text } else { p.text_muted });
    if collapsed {
        item = item.justify_center().help(route.title()).child(glyph);
        if let Some((_, tone)) = badge {
            item = item.child(el().absolute(36.0, 7.0).size(7.0, 7.0).radius(3.5).fill(p.tone(tone).fg).a11y_hidden());
        }
        return item;
    }
    item = item.px(10.0).child(glyph).child(text(route.title()).font(ty::BODY_MEDIUM).color(ink).grow(1.0).truncate());
    if let Some((label, tone)) = badge {
        item = item.child(views::badge(t, label, tone));
    }
    item
}

/// `● v8.4 · Live`: toggles the About popover (it replaces the old Management Center Info page).
fn status_pill(s: &AppState, t: &Theme, collapsed: bool) -> El {
    let p = &t.p;
    let live = s.session.connected();
    let dot_color = if live { p.ok.fg } else { p.err.fg };
    let label = format!("{} · {}", s.session.version_label(), if live { "Live" } else { "Offline" });
    let dot = el().key("status-dot").size(7.0, 7.0).radius(3.5).fill(dot_color).box_shadow(rune::Shadow {
        y: 0.0,
        blur: 6.0,
        color: dot_color.alpha(0.6),
        ..rune::Shadow::default()
    });
    let mut pill = row()
        .key("rail-status")
        .role("button")
        .label(format!("About this server, {label}"))
        .expanded(s.about_open)
        .focusable(true)
        .h(30.0)
        .radius(15.0)
        .center_y()
        .gap(8.0)
        .fill(if s.about_open { p.overlay } else { p.raised })
        .border(metrics::BORDER, p.border)
        .hover(p.hover)
        .press(p.press)
        .on_press(|s: &mut AppState| s.about_open = !s.about_open)
        .child(dot);
    if collapsed {
        pill = pill.w(30.0).justify_center().help(label);
    } else {
        pill = pill.px(10.0).child(text(label).font(ty::LABEL).color(p.text_muted).truncate());
    }
    pill
}

fn collapse_button(t: &Theme, collapsed: bool) -> El {
    let p = &t.p;
    let (glyph, label) = if collapsed { (&icons::EXPAND, "Expand sidebar") } else { (&icons::COLLAPSE, "Collapse sidebar") };
    el().key("rail-collapse")
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(30.0, 30.0)
        .radius(metrics::CONTROL_RADIUS)
        .center()
        .hover(p.hover)
        .press(p.press)
        .on_press(|s: &mut AppState| s.rail_collapsed = !s.rail_collapsed)
        .child(icon(glyph, 16.0).color(p.text_muted))
}

// ---------------------------------------------------------------------------------------------
// ⌘K quick actions
// ---------------------------------------------------------------------------------------------

/// One ⌘K entry: what it says, where it's grouped, and what it does.
pub struct Command {
    pub key: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub run: fn(&mut AppState),
}

/// Everything ⌘K offers. Wave 2 views may extend this list.
pub fn commands(s: &AppState) -> Vec<Command> {
    let mut list = vec![
        Command { key: "go-usage", label: "Usage", group: "Go to", run: |s| s.navigate(Route::Usage) },
        Command { key: "go-traffic", label: "Traffic", group: "Go to", run: |s| s.navigate(Route::Traffic) },
        Command { key: "go-quotas", label: "Quotas", group: "Go to", run: |s| s.navigate(Route::Quotas) },
        Command { key: "go-routing", label: "Routing", group: "Go to", run: |s| s.navigate(Route::Routing) },
        Command {
            key: "add-provider",
            label: "Add provider…",
            group: "Add",
            run: |s| {
                s.open_settings(SettingsTab::Providers);
                s.settings.quick_add.open = true;
            },
        },
        Command {
            key: "add-proxy-key",
            label: "Add proxy key…",
            group: "Add",
            run: |s| s.open_settings(SettingsTab::ProxyKeys),
        },
    ];
    for tab in SettingsTab::ALL {
        if tab == SettingsTab::Plugins && !s.session.plugins_supported {
            continue;
        }
        list.push(Command {
            key: match tab {
                SettingsTab::Providers => "settings-providers",
                SettingsTab::ProxyKeys => "settings-proxy-keys",
                SettingsTab::ProxyConfig => "settings-proxy-config",
                SettingsTab::ModelsCatalog => "settings-models",
                SettingsTab::Plugins => "settings-plugins",
                SettingsTab::Backup => "settings-backup",
            },
            label: tab.title(),
            group: "Settings",
            run: match tab {
                SettingsTab::Providers => |s| s.open_settings(SettingsTab::Providers),
                SettingsTab::ProxyKeys => |s| s.open_settings(SettingsTab::ProxyKeys),
                SettingsTab::ProxyConfig => |s| s.open_settings(SettingsTab::ProxyConfig),
                SettingsTab::ModelsCatalog => |s| s.open_settings(SettingsTab::ModelsCatalog),
                SettingsTab::Plugins => |s| s.open_settings(SettingsTab::Plugins),
                SettingsTab::Backup => |s| s.open_settings(SettingsTab::Backup),
            },
        });
    }
    list.extend([
        Command {
            key: "theme-cycle",
            label: "Cycle theme (System → Dark → Light)",
            group: "View",
            run: |s| {
                s.theme_mode = match s.theme_mode {
                    ThemeMode::System => ThemeMode::Dark,
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::System,
                }
            },
        },
        Command { key: "rail-toggle", label: "Toggle sidebar", group: "View", run: |s| s.rail_collapsed = !s.rail_collapsed },
        Command { key: "about", label: "About this server", group: "View", run: |s| s.about_open = true },
        Command { key: "logout", label: "Disconnect", group: "Session", run: views::login::sign_out },
    ]);
    list
}

/// Commands matching the palette's query (case-insensitive substring on label and group).
pub fn matching_commands(s: &AppState) -> Vec<Command> {
    let q = s.palette.query.text.trim().to_lowercase();
    commands(s)
        .into_iter()
        .filter(|c| q.is_empty() || c.label.to_lowercase().contains(&q) || c.group.to_lowercase().contains(&q))
        .collect()
}

pub fn open_palette(s: &mut AppState, tx: &mut Tx) {
    if !s.session.connected() {
        return;
    }
    s.palette.open = true;
    s.palette.highlighted = 0;
    s.palette.query = rune::TextEdit::new("");
    s.about_open = false;
    tx.focus_when_shown("palette-query", false);
}

fn run_highlighted(s: &mut AppState) {
    let list = matching_commands(s);
    if let Some(cmd) = list.get(s.palette.highlighted.min(list.len().saturating_sub(1))) {
        let run = cmd.run;
        s.palette.open = false;
        run(s);
        ensure_route_loaded(s);
    }
}

fn command_palette(s: &AppState, t: &Theme, layer: &mut Vec<El>) {
    if !s.palette.open {
        return;
    }
    let p = &t.p;
    let list = matching_commands(s);
    let highlighted = s.palette.highlighted.min(list.len().saturating_sub(1));
    let query = TextInput::new(&s.palette.query)
        .label("Jump to or add")
        .placeholder("Type a view, setting or action…")
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.palette.query)
        .on_change(|s: &mut AppState, _: &mut Tx| s.palette.highlighted = 0)
        .on_key(|s: &mut AppState, ev: &KeyEvent, _: &mut Tx| match ev.key {
            Key::Down => {
                let last = matching_commands(s).len().saturating_sub(1);
                s.palette.highlighted = s.palette.highlighted.saturating_add(1).min(last);
                true
            }
            Key::Up => {
                s.palette.highlighted = s.palette.highlighted.saturating_sub(1);
                true
            }
            _ => false,
        })
        .on_submit(|s: &mut AppState, _: &mut Tx| run_highlighted(s))
        .build(&t.k)
        .key("palette-query");

    let mut rows = col().key("palette-results").role("listbox").label("Results").w_full().gap(1.0);
    let mut last_group = "";
    for (i, cmd) in list.iter().enumerate() {
        if cmd.group != last_group {
            last_group = cmd.group;
            rows = rows.child(text(cmd.group).font(ty::SECTION).color(p.text_faint).px(10.0).pt(8.0).pb(2.0));
        }
        let selected = i == highlighted;
        let run = cmd.run;
        rows = rows.child(
            row()
                .key(cmd.key)
                .role("option")
                .label(cmd.label)
                .w_full()
                .h(32.0)
                .px(10.0)
                .radius(6.0)
                .center_y()
                .fill(if selected { p.overlay } else { rune::Color::TRANSPARENT })
                .hover(p.hover)
                .press(p.press)
                .child(text(cmd.label).font(ty::BODY).color(if selected { p.text } else { p.text_muted }).truncate())
                .on_press(move |s: &mut AppState| {
                    s.palette.open = false;
                    run(s);
                    ensure_route_loaded(s);
                }),
        );
    }
    if list.is_empty() {
        rows = rows.child(text("No matches").font(ty::BODY).color(p.text_faint).padding(12.0));
    }

    let body = col()
        .w_full()
        .px(12.0)
        .pb(12.0)
        .gap(8.0)
        .child(query)
        .child(col().key("palette-scroll").w_full().h(300.0).min_h(0.0).clip_soft(0.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(10.0).child(rows));
    Dialog::new("palette", "Jump / Add")
        .open(true)
        .width(520.0)
        .fit()
        .click_outside(true)
        .on_close(|s: &mut AppState| s.palette.open = false)
        .child(body)
        .build(&t.k, layer);
}

// ---------------------------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------------------------

fn toasts(s: &AppState, t: &Theme) -> El {
    let mut stack = col()
        .key("toasts")
        .role("status")
        .live_region(rune::LiveRegion::Polite)
        .pin(None, None, Some(16.0), Some(16.0))
        .w(320.0)
        .gap(8.0);
    for toast in &s.toasts {
        stack = stack.child(toast_card(toast, t));
    }
    stack
}

fn toast_card(toast: &Toast, t: &Theme) -> El {
    let p = &t.p;
    let tone = p.tone(toast.tone);
    let id = toast.id;
    row()
        .key(format!("toast-{id}"))
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .center_y()
        .radius(metrics::CARD_RADIUS)
        .fill(p.raised)
        .border(metrics::BORDER, tone.border)
        .shadow(8.0, 24.0, p.shadow)
        .transition(rune::Transition::default())
        .child(el().size(8.0, 8.0).radius(4.0).fill(tone.fg).a11y_hidden())
        .child(text(toast.text.clone()).font(ty::BODY).color(p.text).grow(1.0).wrap())
        .child(
            el().key(format!("toast-{id}-dismiss"))
                .role("button")
                .label("Dismiss")
                .size(22.0, 22.0)
                .radius(5.0)
                .center()
                .hover(p.hover)
                .child(icon(&icons::CLOSE, 12.0).color(p.text_faint))
                .on_press(move |s: &mut AppState| s.dismiss_toast(id)),
        )
}

// ---------------------------------------------------------------------------------------------
// App hooks
// ---------------------------------------------------------------------------------------------

/// `AppSpec::on_key`: ⌘K / Ctrl+K opens quick actions, Escape closes overlays.
pub fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('k') {
        if s.palette.open {
            s.palette.open = false;
        } else {
            open_palette(s, tx);
        }
        return true;
    }
    if ev.is_command('b') && s.session.connected() {
        s.rail_collapsed = !s.rail_collapsed;
        return true;
    }
    if ev.key == Key::Escape {
        if s.palette.open {
            s.palette.open = false;
            return true;
        }
        if s.about_open {
            s.about_open = false;
            return true;
        }
        // View-level overlays, innermost first: confirmations and modals before menus.
        if s.quotas.confirm_delete_card.is_some() {
            s.quotas.confirm_delete_card = None;
            return true;
        }
        if s.quotas.models_modal_card.is_some() {
            s.quotas.models_modal_card = None;
            return true;
        }
        if s.quotas.sort_menu_open || s.quotas.display_menu_open {
            s.quotas.sort_menu_open = false;
            s.quotas.display_menu_open = false;
            return true;
        }
        if s.traffic.error_files_open {
            s.traffic.error_files_open = false;
            return true;
        }
    }
    false
}

/// Triggers the active view's initial data fetch when connected and running with a UI handle.
pub fn ensure_route_loaded(s: &mut AppState) {
    if !s.session.connected() || s.handle.is_none() {
        return;
    }
    match s.route {
        Route::Usage => {
            if s.usage.series.is_empty() && !s.usage.loading && s.usage.updated_at.is_none() {
                views::usage::refresh_usage(s);
            }
        }
        Route::Traffic => {
            if s.traffic.entries.is_empty() && !s.traffic.loading {
                views::traffic::fetch_logs(s);
            }
        }
        Route::Quotas => {
            if s.quotas.cards.is_empty() && !s.quotas.loading && s.quotas.updated_at.is_none() {
                views::quotas::refresh_all_quotas(s);
            }
        }
        Route::Routing => {
            if s.routing.pools.is_empty() && !s.routing.loading {
                views::routing::load_routing(s);
            }
        }
        Route::Settings(tab) => {
            // Only (re)load when the active tab has nothing to show yet; tab switches and explicit
            // Refresh buttons inside Settings reload on their own.
            let st = &s.settings;
            let needs_load = match tab {
                SettingsTab::Providers => st.providers.is_empty(),
                SettingsTab::ProxyKeys => st.proxy_keys.is_empty() || !st.config_loaded,
                SettingsTab::ProxyConfig => !st.config_loaded,
                SettingsTab::ModelsCatalog => st.models.is_empty(),
                SettingsTab::Plugins => st.plugins.is_empty(),
                SettingsTab::Backup => false,
            };
            if needs_load && !st.loading {
                views::settings::load_settings_tab(s);
            }
        }
    }
}

/// Seconds between live Traffic polls.
pub const TRAFFIC_POLL_SECS: f64 = 3.0;

/// `AppSpec::poll`: applies Management API client events, expires toasts, drives the live Traffic
/// poll and schedules the next wake-up.
pub fn poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    let events = apply_client_events(s);
    let (changed, next) = s.tick_toasts(now);
    let was_loading = s.traffic.loading;
    let wake = [next, poll_traffic(s, now)].into_iter().flatten().reduce(f64::min);
    let started_poll = !was_loading && s.traffic.loading;
    if let Some(secs) = wake {
        tx.wake_after(std::time::Duration::from_secs_f64(secs.max(0.05)));
    }
    events || changed || started_poll
}

/// Live incremental Traffic polling while the view is open, unpaused and healthy. The clock lives
/// in `s.traffic.last_poll_at`, so it is per session (logout resets it). A failed poll stops the
/// loop until the user retries (Refresh clears `traffic.error`), so a dead or rejecting backend is
/// not hammered every few seconds. Headless runs (no UI handle) never poll. Returns the seconds
/// until the next poll is due, if one is scheduled.
fn poll_traffic(s: &mut AppState, now: f64) -> Option<f64> {
    let active = s.session.connected()
        && s.route == Route::Traffic
        && !s.traffic.paused
        && s.traffic.error.is_none()
        && s.handle.is_some();
    if !active {
        return None;
    }
    if s.traffic.loading {
        // The answer re-runs poll when it lands; this is only a safety net.
        return Some(TRAFFIC_POLL_SECS);
    }
    let elapsed = s.traffic.last_poll_at.map(|last| now - last);
    match elapsed {
        Some(e) if (0.0..TRAFFIC_POLL_SECS).contains(&e) => Some((TRAFFIC_POLL_SECS - e).max(0.1)),
        _ => {
            s.traffic.last_poll_at = Some(now);
            views::traffic::fetch_logs(s);
            Some(TRAFFIC_POLL_SECS)
        }
    }
}

/// Drains the shared client's event queue (the React client's `unauthorized`,
/// `server-version-update` and `server-plugin-support-update` window events). Returns whether
/// state changed. Events only count while connected: a failed login's 401 is the login form's
/// business, not an expired session.
pub fn apply_client_events(s: &mut AppState) -> bool {
    let events = s.session.client.drain_events();
    if events.is_empty() || !s.session.connected() {
        return false;
    }
    let mut changed = false;
    for event in events {
        match event {
            ClientEvent::Unauthorized => {
                views::login::session_expired(s);
                s.toast(Tone::Warn, "Session expired — please reconnect");
                return true;
            }
            ClientEvent::ServerVersionUpdate { version, build_date } => {
                if version.is_some() && s.session.server_version != version {
                    s.session.server_version = version;
                    changed = true;
                }
                if build_date.is_some() && s.session.server_build_date != build_date {
                    s.session.server_build_date = build_date;
                    changed = true;
                }
            }
            ClientEvent::PluginSupportUpdate { supports_plugin } => {
                if s.session.plugins_supported != supports_plugin {
                    s.session.plugins_supported = supports_plugin;
                    changed = true;
                }
                if !supports_plugin && s.route == Route::Settings(SettingsTab::Plugins) {
                    s.open_settings(SettingsTab::Providers);
                    changed = true;
                }
            }
        }
    }
    changed
}
