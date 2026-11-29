//! Accounts & Quotas: provider tabs, a filter/sort/display toolbar, a responsive grid of
//! per-account credential cards (request health strip, file metadata, grouped quota meters and
//! credential actions), the `MODEL RULES` summary and the reset timeline.
//!
//! Data comes from `GET /credentials` plus each credential's quota fetcher (built-in provider
//! queries via `POST /requests/api-call` or plugin quota via `POST /plugins/{id}/quota`); see
//! [`refresh_all_quotas`] and [`refresh_single_quota`].
//! Credential actions (status toggle, token refresh, download, delete, models) go through
//! `crate::api::providers`. Every async answer is dropped when the session revision changed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::shape::Shape;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Icon, ScrollSpec, Tx, canvas_with, col, el, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, ControlSize, Dialog, IconButton, Placement, Popover, SegmentedControl, Select,
    Switch, TextInput,
};

use crate::api::types::{AuthFileItem, PluginList, QuotaSnapshot};
use crate::api::{self, ApiClient};
use crate::state::{
    AppState, QuotaCard, QuotaSort, QuotaStatusFilter, QuotaWindow, QuotaWindowGroup, QuotasState, ResetEvent,
    Route, SettingsTab, spawn_task,
};
use crate::theme::{Theme, Tone, icons, metrics, srgb, ty};
use crate::views::{badge, empty_state, page};

/// Slots in the REQUESTS health strip.
const REQUEST_SLOTS: usize = 20;
/// Bold, tabular status readout on quota meters ("91% remaining").
const STATUS: TextStyle = TextStyle::new(12.0, 650.0).features("'tnum' 1");
/// Account identity on a card header.
const ACCOUNT: TextStyle = TextStyle::new(13.5, 650.0);

// Icons this view needs that the shared set doesn't carry (stroked with `currentColor`).
static TRASH: Icon = Icon {
    name: "cpamc-quotas-trash",
    view: 24.0,
    body: r#"<path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static MODELS: Icon = Icon {
    name: "cpamc-quotas-models",
    view: 24.0,
    body: r#"<path d="M12 3l8 4.5-8 4.5-8-4.5L12 3zM4 12l8 4.5 8-4.5M4 16.5l8 4.5 8-4.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static SLIDERS: Icon = Icon {
    name: "cpamc-quotas-sliders",
    view: 24.0,
    body: r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="15" cy="7" r="2" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="9" cy="17" r="2" fill="none" stroke="currentColor" stroke-width="1.8"/>"#,
};
static CHEVRON_DOWN: Icon = Icon {
    name: "cpamc-quotas-chevron-down",
    view: 24.0,
    body: r#"<path d="M6 9l6 6 6-6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static CHEVRON_RIGHT: Icon = Icon {
    name: "cpamc-quotas-chevron-right",
    view: 24.0,
    body: r#"<path d="M9 6l6 6-6 6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

// =============================================================================================
// View
// =============================================================================================

pub fn view(s: &AppState, _cx: &mut Cx<AppState>, t: &Theme, layer: &mut Vec<El>) -> El {
    let q = &s.quotas;
    let now = api::http::now_ms() / 1000;

    let mut body = col()
        .key("quotas-body")
        .w_full()
        .gap(14.0)
        .child(provider_tabs(q, t))
        .child(controls(q, t, layer));
    if let Some(err) = &q.error {
        body = body.child(banner(t, "quotas-error", Tone::Err, err));
    }
    let selected = q.cards.iter().filter(|c| c.selected).count();
    if selected > 0 {
        body = body.child(bulk_bar(t, selected));
    }
    body = body.child(card_grid(s, t, now)).child(model_rules(s, t)).child(timeline(q, t, now));

    if let Some(c) = q.models_modal_card.as_ref().and_then(|id| q.cards.iter().find(|c| &c.id == id)) {
        models_dialog(c, t, layer);
    }

    page(t, "quotas", "Accounts & Quotas", Route::Quotas.subtitle(), Some(header_meta(q, t)), body)
}

/// Right side of the page header: freshness, credential count and the low-headroom flag.
fn header_meta(q: &QuotasState, t: &Theme) -> El {
    let p = &t.p;
    let updated = match (q.loading, q.updated_at) {
        (true, _) => "Refreshing…".to_owned(),
        (false, Some(at)) => format!("Updated {}", fmt_local(at * 1000, "%H:%M:%S")),
        (false, None) => "Not refreshed yet".to_owned(),
    };
    let mut r = row()
        .key("quotas-meta")
        .gap(8.0)
        .center_y()
        .child(text(updated).font(ty::SMALL).color(p.text_faint).nowrap())
        .child(badge(t, format!("{} credentials", q.cards.len()), Tone::Neutral));
    let low = q.low_headroom_count();
    if low > 0 {
        r = r.child(badge(t, format!("{low} low headroom"), Tone::Warn));
    }
    r
}

// ---------------------------------------------------------------------------------------------
// Provider tabs and controls
// ---------------------------------------------------------------------------------------------

fn provider_tabs(q: &QuotasState, t: &Theme) -> El {
    // Grouped case-insensitively under the Title Case display label (`Claude`, `Codex`, …).
    let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for c in &q.cards {
        let label = provider_label(&c.provider);
        counts.entry(label.to_ascii_lowercase()).or_insert_with(|| (label, 0)).1 += 1;
    }
    let all_active = q.provider_tab == "all";
    let mut strip = row()
        .key("quotas-tabs")
        .role("toolbar")
        .label("Providers")
        .w_full()
        .gap(2.0)
        .flex_wrap()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.p.divider)
        .child(provider_tab(t, "all", "All", q.cards.len(), None, all_active));
    for (provider, n) in counts.values() {
        let active = !all_active && q.provider_tab.eq_ignore_ascii_case(provider);
        strip = strip.child(provider_tab(t, provider, provider, *n, Some(provider_color(t, provider)), active));
    }
    strip
}

fn provider_tab(t: &Theme, value: &str, label: &str, count: usize, dot: Option<Color>, active: bool) -> El {
    let p = &t.p;
    let value = value.to_owned();
    let mut r = row()
        .key(format!("quotas-tab-{}", slug(&value)))
        .role("button")
        .label(format!("{label} ({count})"))
        .checked(active)
        .focusable(true)
        .h(36.0)
        .px(10.0)
        .gap(7.0)
        .center_y()
        .corners([6.0, 6.0, 0.0, 0.0])
        .hover(p.hover)
        .press(p.press)
        .border_sides([0.0, 0.0, 2.0, 0.0], if active { p.accent } else { p.accent.alpha(0.0) })
        .on_press(move |s: &mut AppState| s.quotas.provider_tab = value.clone());
    if let Some(dot) = dot {
        r = r.child(el().size(8.0, 8.0).radius(4.0).fill(dot).a11y_hidden());
    }
    r.child(text(label.to_owned()).font(ty::LABEL).color(if active { p.text } else { p.text_muted }).nowrap())
        .child(
            el().h(18.0)
                .min_w(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(if active { p.accent_soft } else { p.raised })
                .child(text(count.to_string()).font(ty::BADGE).color(if active { p.accent_text } else { p.text_muted })),
        )
}

fn controls(q: &QuotasState, t: &Theme, layer: &mut Vec<El>) -> El {
    let search = TextInput::new(&q.search)
        .label("Search credentials")
        .placeholder("Search name, account, provider, or error…")
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.quotas.search)
        .build(&t.k);

    let statuses = QuotaStatusFilter::ALL.map(QuotaStatusFilter::label);
    let status = SegmentedControl::new(&statuses, Some(q.status_filter.index()))
        .fit()
        .label("Status")
        .on_pick(|s: &mut AppState, i: usize, _: &mut Tx| {
            s.quotas.status_filter = QuotaStatusFilter::ALL[i.min(QuotaStatusFilter::ALL.len() - 1)];
        })
        .build(&t.k)
        .key("quotas-status");

    let sorts = QuotaSort::ALL.map(QuotaSort::label);
    let sort = Select::new("quotas-sort", &sorts)
        .label("Sort by")
        .current(Some(q.sort.label()))
        .width(150.0)
        .open(q.sort_menu_open)
        .on_toggle(|s: &mut AppState| s.quotas.sort_menu_open = !s.quotas.sort_menu_open)
        .on_close(|s: &mut AppState| s.quotas.sort_menu_open = false)
        .on_choose(|s: &mut AppState, v: &str, _: &mut Tx| {
            if let Some(sort) = QuotaSort::ALL.into_iter().find(|o| o.label() == v) {
                s.quotas.sort = sort;
            }
            s.quotas.sort_menu_open = false;
        })
        .build(&t.k, layer);

    let display_trigger = Button::new("Display options")
        .icon(&SLIDERS)
        .variant(ButtonVariant::Outline)
        .expanded(q.display_menu_open)
        .on_press(|s: &mut AppState| s.quotas.display_menu_open = !s.quotas.display_menu_open)
        .build(&t.k)
        .key("quotas-display-btn");
    let menu = col()
        .key("quotas-display-menu")
        .w(240.0)
        .gap(10.0)
        .padding(4.0)
        .child(text("Display options").font(ty::SECTION).color(t.p.text_faint))
        .child(switch_row(t, "Compact cards", q.display_compact, |s| {
            s.quotas.display_compact = !s.quotas.display_compact;
        }))
        .child(switch_row(t, "Show REQUESTS bar", q.show_requests_bar, |s| {
            s.quotas.show_requests_bar = !s.quotas.show_requests_bar;
        }))
        .child(switch_row(t, "Show Quota box", q.show_quota_box, |s| {
            s.quotas.show_quota_box = !s.quotas.show_quota_box;
        }));
    let display = Popover::new("quotas-display")
        .trigger(display_trigger)
        .open(q.display_menu_open)
        .placement(Placement::BottomEnd)
        .gutter(6.0)
        .child(menu)
        .on_close(|s: &mut AppState| s.quotas.display_menu_open = false)
        .build(&t.k, layer);

    let refresh = Button::new(if q.loading { "Refreshing…" } else { "Refresh all" })
        .icon(&icons::REFRESH)
        .variant(if q.loading { ButtonVariant::Loading } else { ButtonVariant::Contrast })
        .disabled(q.loading)
        .on_press(refresh_all_quotas)
        .build(&t.k)
        .key("quotas-refresh-all");

    row()
        .key("quotas-controls")
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(row().key("quotas-search").grow(1.0).min_w(240.0).child(search))
        .child(status)
        .child(sort)
        .child(display)
        .child(refresh)
}

fn switch_row(t: &Theme, label: &str, on: bool, toggle: fn(&mut AppState)) -> El {
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(text(label.to_owned()).font(ty::BODY).color(t.p.text))
        .child(Switch::new(on).label(label).hide_label().on_toggle(move |s: &mut AppState| toggle(s)).build(&t.k))
}

fn bulk_bar(t: &Theme, selected: usize) -> El {
    let p = &t.p;
    row()
        .key("quotas-bulk")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(metrics::CONTROL_RADIUS)
        .fill(p.accent_soft)
        .border(metrics::BORDER, p.accent.alpha(0.35))
        .child(text(format!("{selected} selected")).font(ty::LABEL).color(p.accent_text))
        .child(spacer())
        .child(
            Button::new("Enable")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| set_selected_enabled(s, true))
                .build(&t.k)
                .key("quotas-bulk-enable"),
        )
        .child(
            Button::new("Disable")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| set_selected_enabled(s, false))
                .build(&t.k)
                .key("quotas-bulk-disable"),
        )
        .child(
            Button::new("Clear selection")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.quotas.cards.iter_mut().for_each(|c| c.selected = false))
                .build(&t.k)
                .key("quotas-bulk-clear"),
        )
}

// ---------------------------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------------------------

fn card_grid(s: &AppState, t: &Theme, now: i64) -> El {
    let q = &s.quotas;
    if q.cards.is_empty() {
        let (title, body) = if q.loading {
            ("Loading credentials…", "Fetching credentials and their quota windows.")
        } else {
            ("No credentials", "Add providers in Settings, then refresh to load quota windows.")
        };
        return col().key("quota-grid-empty").w_full().child(empty_state(t, title, body));
    }
    let cards = q.sorted();
    if cards.is_empty() {
        return col()
            .key("quota-grid-empty")
            .w_full()
            .child(empty_state(t, "No matching credentials", "Adjust the provider tab, status filter or search."));
    }
    col()
        .key("quota-grid")
        .w_full()
        .auto_fit_columns(420.0)
        .gap(12.0)
        .children(cards.into_iter().map(|c| quota_card(q, t, c, now)).collect::<Vec<_>>())
}

fn quota_card(q: &QuotasState, t: &Theme, c: &QuotaCard, now: i64) -> El {
    let p = &t.p;
    let compact = q.display_compact;
    let mut card = col()
        .key(format!("quota-card-{}", slug(&c.id)))
        .w_full()
        .min_w(0.0)
        .padding(if compact { 12.0 } else { 16.0 })
        .gap(if compact { 10.0 } else { 12.0 })
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, if c.selected { p.accent } else { p.border })
        .child(card_header(t, c));
    if q.show_requests_bar && !compact {
        card = card.child(requests_strip(t, c));
    }
    if !compact {
        let meta: Vec<&str> = [c.file_size.as_deref(), c.modified_at.as_deref()].into_iter().flatten().collect();
        if !meta.is_empty() {
            card = card.child(text(meta.join(" · ")).font(ty::MONO_SMALL).color(p.text_faint).truncate());
        }
    }
    if q.show_quota_box {
        card = card.child(quota_box(t, c, now, compact));
    } else if let Some(err) = &c.error {
        card = card.child(banner(t, &format!("quota-card-err-{}", slug(&c.id)), Tone::Err, err));
    }
    card.child(spacer()).child(hairline_rule(t)).child(card_footer(q, t, c))
}

fn card_header(t: &Theme, c: &QuotaCard) -> El {
    let p = &t.p;
    let id = c.id.clone();
    let check = Checkbox::new(c.selected)
        .label(format!("Select {}", c.label))
        .hide_label()
        .on_toggle(move |s: &mut AppState| {
            if let Some(card) = s.quotas.cards.iter_mut().find(|x| x.id == id) {
                card.selected = !card.selected;
            }
        })
        .build(&t.k);
    let identity = if c.label.is_empty() { &c.account } else { &c.label };
    let mut title = row()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(provider_pill(t, &provider_label(&c.provider)))
        .child(text(identity.clone()).font(ACCOUNT).color(p.text).truncate());
    if c.disabled {
        title = title.child(badge(t, "Disabled", Tone::Neutral));
    }
    if c.loading {
        title = title.child(badge(t, "Updating", Tone::Info));
    } else if c.is_problem() {
        title = title.child(badge(t, if c.error.is_some() { "Error" } else { "Low" }, if c.error.is_some() { Tone::Err } else { Tone::Warn }));
    }
    let mut ident = col().grow(1.0).min_w(0.0).gap(3.0).child(title);
    if !c.account.is_empty() && c.account != *identity {
        ident = ident.child(text(c.account.clone()).font(ty::SMALL).color(p.text_muted).truncate());
    }
    ident = ident.child(text(c.filename.clone()).font(ty::MONO_SMALL).color(p.text_faint).truncate_middle());
    row().w_full().gap(10.0).items_start().child(el().pt(1.0).child(check)).child(ident)
}

fn provider_pill(t: &Theme, provider: &str) -> El {
    let color = provider_color(t, provider);
    let ink = color.mix(t.p.text, if t.dark { 0.15 } else { 0.45 });
    row()
        .h(20.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(10.0)
        .fill(color.alpha(0.16))
        .border(metrics::BORDER, color.alpha(0.42))
        .child(el().size(6.0, 6.0).radius(3.0).fill(color).a11y_hidden())
        .child(text(provider.to_owned()).font(ty::BADGE).color(ink).nowrap())
}

fn requests_strip(t: &Theme, c: &QuotaCard) -> El {
    let p = &t.p;
    let total = c.success_count + c.failure_count;
    let rate = if total == 0 { "--".to_owned() } else { format!("{:.0}%", c.success_count as f64 * 100.0 / total as f64) };
    let rate_color = if total == 0 {
        p.text_faint
    } else {
        headroom_color(t, c.success_count as f32 / total as f32)
    };
    let slots = request_slots(&c.recent_requests);
    let (ok, bad, idle) = (p.ok.fg, p.err.fg, p.text_faint.alpha(0.22));
    let bar = canvas_with(move |[w, h], _scale| {
        let gap = 3.0;
        let bw = ((w - gap * (REQUEST_SLOTS as f32 - 1.0)) / REQUEST_SLOTS as f32).max(1.0);
        let mut shape = Shape::new();
        for (i, slot) in slots.iter().enumerate() {
            let color = match slot {
                Some(true) => ok,
                Some(false) => bad,
                None => idle,
            };
            shape = shape.rounded_rect([i as f32 * (bw + gap), 0.0, bw, h], 2.5, color);
        }
        shape
    })
    .key(format!("quota-req-bar-{}", slug(&c.id)))
    .grow(1.0)
    .h(14.0)
    .a11y_hidden();
    col()
        .w_full()
        .gap(6.0)
        .label(format!("Requests: {} succeeded, {} failed", c.success_count, c.failure_count))
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(text("REQUESTS").font(ty::SECTION).color(p.text_faint))
                .child(
                    row()
                        .gap(12.0)
                        .child(text(format!("Success {}", c.success_count)).font(ty::MONO_SMALL).color(if c.success_count > 0 { p.ok.fg } else { p.text_faint }))
                        .child(
                            text(format!("Failure {}", c.failure_count))
                                .font(ty::MONO_SMALL)
                                .color(if c.failure_count > 0 { p.err.fg } else { p.text_faint }),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(bar)
                .child(el().w(40.0).child(spacer()).child(text(rate).font(ty::NUM).color(rate_color).nowrap())),
        )
}

fn quota_box(t: &Theme, c: &QuotaCard, now: i64, compact: bool) -> El {
    let p = &t.p;
    let id = c.id.clone();
    let mut b = col()
        .key(format!("quota-box-{}", slug(&c.id)))
        .w_full()
        .padding(if compact { 10.0 } else { 12.0 })
        .gap(if compact { 8.0 } else { 10.0 })
        .radius(8.0)
        .fill(p.raised)
        .border(metrics::BORDER, p.border);

    if let Some(plan) = &c.plan {
        b = b.child(
            row().gap(6.0).center_y().child(
                row()
                    .h(20.0)
                    .px(8.0)
                    .gap(4.0)
                    .center_y()
                    .radius(10.0)
                    .fill(p.accent_soft)
                    .child(text("Plan").font(ty::BADGE).color(p.text_muted))
                    .child(text(plan.clone()).font(ty::BADGE).color(p.accent_text)),
            ),
        );
    }
    if c.extra_usage_status.is_some() || c.extra_usage_detail.is_some() {
        let mut extra = row().w_full().gap(8.0).center_y().child(text("Extra Usage").font(ty::LABEL).color(p.text));
        if let Some(status) = &c.extra_usage_status {
            extra = extra.child(badge(t, status.clone(), status_tone(status)));
        }
        extra = extra.child(spacer());
        if let Some(detail) = &c.extra_usage_detail {
            extra = extra.child(
                text(detail.clone()).font(ty::MONO_SMALL).color(p.text_faint).truncate().min_w(0.0).shrink(),
            );
        }
        b = b.child(extra);
    }

    let mut meters = 0usize;
    for (gi, g) in c.groups.iter().enumerate() {
        if g.windows.is_empty() {
            continue;
        }
        let mut group = col().w_full().gap(if compact { 6.0 } else { 9.0 });
        if let Some(heading) = &g.heading {
            group = group.child(text(heading.to_uppercase()).font(ty::SECTION).color(p.text_faint));
        }
        for (wi, w) in g.windows.iter().enumerate() {
            group = group.child(meter(t, &format!("quota-meter-{}-{gi}-{wi}", slug(&c.id)), w, now, compact));
            meters += 1;
        }
        b = b.child(group);
    }
    if !c.windows.is_empty() {
        let mut flat = col().w_full().gap(if compact { 6.0 } else { 9.0 });
        for (wi, w) in c.windows.iter().enumerate() {
            flat = flat.child(meter(t, &format!("quota-meter-{}-w{wi}", slug(&c.id)), w, now, compact));
            meters += 1;
        }
        b = b.child(flat);
    }
    if meters == 0 && c.error.is_none() {
        let msg = if c.loading { "Fetching quota…" } else { "No quota windows reported for this credential." };
        b = b.child(text(msg).font(ty::SMALL).color(p.text_faint));
    }
    if let Some(err) = &c.error {
        b = b.child(banner(t, &format!("quota-box-err-{}", slug(&c.id)), Tone::Err, err));
    }
    b.child(
        row().w_full().child(spacer()).child(
            Button::new(if c.loading { "Refreshing…" } else { "Refresh quota" })
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(c.loading)
                .on_press(move |s: &mut AppState| refresh_single_quota(s, &id))
                .build(&t.k)
                .key(format!("quota-refresh-{}", slug(&c.id))),
        ),
    )
}

fn meter(t: &Theme, key: &str, w: &QuotaWindow, now: i64, compact: bool) -> El {
    let p = &t.p;
    let remaining = (1.0 - w.used).clamp(0.0, 1.0);
    let status = w.status_text.clone().unwrap_or_else(|| format!("{:.0}% remaining", remaining * 100.0));
    let reset = w.reset_label.clone().or_else(|| w.resets_at.map(|at| reset_readout(at, now)));
    let color = headroom_color(t, remaining);
    let track = p.text_faint.alpha(0.18);
    let bar = canvas_with(move |[bw, h], _scale| {
        let r = h * 0.5;
        let mut shape = Shape::new().rounded_rect([0.0, 0.0, bw, h], r, track);
        let fill = (bw * remaining).max(if remaining > 0.0 { h } else { 0.0 });
        if fill > 0.0 {
            shape = shape.rounded_rect([0.0, 0.0, fill.min(bw), h], r, color);
        }
        shape
    })
    .key(format!("{key}-bar"))
    .w_full()
    .h(if compact { 4.0 } else { 6.0 })
    .a11y_hidden();

    let mut right = row().gap(8.0).center_y().child(text(status.clone()).font(STATUS).color(p.text).nowrap());
    if let (Some(reset), false) = (&reset, compact) {
        right = right.child(text(reset.clone()).font(ty::SMALL).color(p.text_faint).nowrap());
    }
    col()
        .key(key.to_owned())
        .w_full()
        .gap(5.0)
        .label(format!("{}: {}{}", w.name, status, reset.map(|r| format!(", {r}")).unwrap_or_default()))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(text(w.name.clone()).font(ty::BODY).color(p.text_muted).truncate())
                .child(spacer())
                .child(right),
        )
        .child(bar)
}

fn card_footer(q: &QuotasState, t: &Theme, c: &QuotaCard) -> El {
    let p = &t.p;
    let key = slug(&c.id);
    if q.confirm_delete_card.as_deref() == Some(c.id.as_str()) {
        let id = c.id.clone();
        return row()
            .key(format!("quota-confirm-{key}"))
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .radius(metrics::CONTROL_RADIUS)
            .fill(p.err.bg)
            .border(metrics::BORDER, p.err.border)
            .child(text(format!("Delete {}?", c.filename)).font(ty::LABEL).color(p.err.fg).truncate())
            .child(spacer())
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.quotas.confirm_delete_card = None)
                    .build(&t.k)
                    .key(format!("quota-confirm-cancel-{key}")),
            )
            .child(
                Button::new("Delete")
                    .icon(&TRASH)
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState| delete_card(s, &id))
                    .build(&t.k)
                    .key(format!("quota-confirm-delete-{key}")),
            );
    }

    let (models_id, refresh_id, download_id, delete_id, toggle_id) =
        (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone());
    let models_label = if c.models.is_empty() { "Models".to_owned() } else { format!("Models ({})", c.models.len()) };
    let delete = el()
        .key(format!("quota-delete-{key}"))
        .role("button")
        .label(format!("Delete {}", c.filename))
        .help("Delete credential")
        .focusable(true)
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .hover(p.err.bg)
        .press(p.err.border)
        .child(icon(&TRASH, 14.0).color(p.err.fg))
        .on_press(move |s: &mut AppState| s.quotas.confirm_delete_card = Some(delete_id.clone()));
    row()
        .key(format!("quota-footer-{key}"))
        .w_full()
        .gap(4.0)
        .center_y()
        .child(
            Button::new(models_label)
                .icon(&MODELS)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| open_models(s, &models_id))
                .build(&t.k)
                .key(format!("quota-models-{key}")),
        )
        .child(
            IconButton::new(&icons::REFRESH)
                .label("Refresh credential tokens")
                .help("Refresh credential tokens")
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| refresh_credential_tokens(s, &refresh_id))
                .build(&t.k)
                .key(format!("quota-cred-refresh-{key}")),
        )
        .child(
            IconButton::new(&icons::DOWNLOAD)
                .label("Download JSON")
                .help("Download credential JSON")
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| download_credential_json(s, &download_id))
                .build(&t.k)
                .key(format!("quota-download-{key}")),
        )
        .child(
            IconButton::new(&icons::SETTINGS)
                .label("Edit in Settings")
                .help("Edit provider settings")
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.open_settings(SettingsTab::Providers);
                    crate::shell::ensure_route_loaded(s);
                })
                .build(&t.k)
                .key(format!("quota-edit-{key}")),
        )
        .child(delete)
        .child(spacer())
        .child(
            Switch::new(!c.disabled)
                .label("Enabled")
                .on_toggle(move |s: &mut AppState| toggle_enabled(s, &toggle_id))
                .build(&t.k)
                .key(format!("quota-enabled-{key}")),
        )
}

fn models_dialog(c: &QuotaCard, t: &Theme, layer: &mut Vec<El>) {
    let p = &t.p;
    let mut body = col().w_full().gap(8.0);
    if c.models.is_empty() {
        body = body.child(text("No models reported for this credential yet.").font(ty::SMALL).color(p.text_faint));
    } else {
        let mut list = col().w_full().gap(2.0);
        for (i, m) in c.models.iter().enumerate() {
            list = list.child(
                row()
                    .key(format!("quota-model-{i}"))
                    .w_full()
                    .px(8.0)
                    .py(5.0)
                    .radius(6.0)
                    .fill(if i % 2 == 0 { p.raised } else { p.surface })
                    .child(text(m.clone()).font(ty::MONO).color(p.text).truncate()),
            );
        }
        body = body
            .child(text(format!("{} models", c.models.len())).font(ty::SMALL).color(p.text_muted))
            .child(
                col()
                    .key("quota-models-scroll")
                    .w_full()
                    .max_h(340.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .scroll_edge_fade(10.0)
                    .child(list),
            );
    }
    Dialog::new("quota-models-dialog", format!("Models · {}", if c.label.is_empty() { &c.filename } else { &c.label }))
        .description(format!("{} · {}", c.provider, c.filename))
        .open(true)
        .width(460.0)
        .fit()
        .click_outside(true)
        .on_close(|s: &mut AppState| s.quotas.models_modal_card = None)
        .child(body)
        .build(&t.k, layer);
}

// ---------------------------------------------------------------------------------------------
// Model rules and reset timeline
// ---------------------------------------------------------------------------------------------

fn model_rules(s: &AppState, t: &Theme) -> El {
    let p = &t.p;
    let open = s.quotas.model_rules_open;
    let r = &s.routing;
    let header = row()
        .key("quotas-rules-toggle")
        .role("button")
        .label("Model rules")
        .expanded(open)
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .py(2.0)
        .center_y()
        .radius(6.0)
        .hover(p.hover)
        .on_press(|s: &mut AppState| s.quotas.model_rules_open = !s.quotas.model_rules_open)
        .child(icon(if open { &CHEVRON_DOWN } else { &CHEVRON_RIGHT }, 14.0).color(p.text_muted))
        .child(text("MODEL RULES").font(ty::SECTION).color(p.text_muted))
        .child(badge(t, format!("{} excluded", r.exclusions.len()), Tone::Neutral))
        .child(badge(t, format!("{} aliases", r.aliases.len()), Tone::Neutral))
        .child(spacer());
    let mut section = col()
        .key("quotas-rules")
        .w_full()
        .padding(14.0)
        .gap(12.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .child(
            row().w_full().gap(8.0).center_y().child(header).child(
                Button::new("Open Routing")
                    .icon(&icons::ROUTING)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| {
                        s.navigate(Route::Routing);
                        crate::shell::ensure_route_loaded(s);
                    })
                    .build(&t.k)
                    .key("quotas-rules-open"),
            ),
        );
    if !open {
        return section;
    }
    const SHOWN: usize = 6;
    let mut excl = col()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(text("OAuth excluded models").font(ty::LABEL).color(p.text));
    if r.exclusions.is_empty() {
        excl = excl.child(text("No exclusions. Every model a credential reports is routable.").font(ty::SMALL).color(p.text_faint).wrap());
    }
    for e in r.exclusions.iter().take(SHOWN) {
        excl = excl.child(rule_row(t, &e.scope, &e.pattern, None));
    }
    if r.exclusions.len() > SHOWN {
        excl = excl.child(text(format!("+{} more", r.exclusions.len() - SHOWN)).font(ty::SMALL).color(p.text_faint));
    }
    let mut aliases = col().w_full().min_w(0.0).gap(6.0).child(text("Model aliases").font(ty::LABEL).color(p.text));
    if r.aliases.is_empty() {
        aliases = aliases.child(text("No aliases. Requests use upstream model names.").font(ty::SMALL).color(p.text_faint).wrap());
    }
    for a in r.aliases.iter().take(SHOWN) {
        aliases = aliases.child(rule_row(t, &a.from, &a.to, (!a.provider.is_empty()).then_some(a.provider.as_str())));
    }
    if r.aliases.len() > SHOWN {
        aliases = aliases.child(text(format!("+{} more", r.aliases.len() - SHOWN)).font(ty::SMALL).color(p.text_faint));
    }
    section = section.child(col().w_full().auto_fit_columns(280.0).gap(16.0).child(excl).child(aliases));
    section
}

fn rule_row(t: &Theme, left: &str, right: &str, tag: Option<&str>) -> El {
    let p = &t.p;
    let mut r = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .child(text(left.to_owned()).font(ty::MONO_SMALL).color(p.text_muted).truncate())
        .child(text("→").font(ty::SMALL).color(p.text_faint))
        .child(text(right.to_owned()).font(ty::MONO_SMALL).color(p.text).truncate());
    if let Some(tag) = tag {
        r = r.child(spacer()).child(badge(t, tag.to_owned(), Tone::Neutral));
    }
    r
}

fn timeline(q: &QuotasState, t: &Theme, now: i64) -> El {
    let p = &t.p;
    let mut section = col()
        .key("quota-timeline")
        .w_full()
        .padding(16.0)
        .gap(10.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .child(text("Reset Timeline").font(ty::TITLE).color(p.text))
                .child(spacer())
                .child(text("Soonest first, across all credentials").font(ty::SMALL).color(p.text_faint)),
        );
    let upcoming: Vec<&ResetEvent> = q.timeline.iter().filter(|e| e.at > now).take(12).collect();
    if upcoming.is_empty() {
        return section.child(text("No upcoming resets.").font(ty::SMALL).color(p.text_faint));
    }
    for (i, e) in upcoming.into_iter().enumerate() {
        let card = q.cards.iter().find(|c| c.id == e.card_id);
        let (who, provider) = card
            .map(|c| (if c.label.is_empty() { c.filename.clone() } else { c.label.clone() }, c.provider.clone()))
            .unwrap_or_else(|| (e.card_id.clone(), String::new()));
        let delta = e.at - now;
        let tone = if delta < 3600 { p.ok.fg } else { p.text };
        section = section.child(
            row()
                .key(format!("quota-reset-{i}"))
                .w_full()
                .gap(10.0)
                .py(4.0)
                .center_y()
                .border_sides([if i == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0], p.divider)
                .child(el().size(8.0, 8.0).radius(4.0).fill(provider_color(t, &provider)).a11y_hidden())
                .child(
                    el().w(78.0)
                        .child(text(format!("in {}", api::quotas::format_countdown(delta))).font(ty::NUM).color(tone).nowrap()),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(text(who).font(ty::BODY_MEDIUM).color(p.text).truncate())
                        .child(text(e.window.clone()).font(ty::SMALL).color(p.text_faint).truncate()),
                )
                .child(text(fmt_local(e.at * 1000, "%-m/%-d, %H:%M")).font(ty::MONO_SMALL).color(p.text_faint).nowrap()),
        );
    }
    section
}

// ---------------------------------------------------------------------------------------------
// Small pieces
// ---------------------------------------------------------------------------------------------

fn banner(t: &Theme, key: &str, tone: Tone, message: &str) -> El {
    let s = t.p.tone(tone);
    row()
        .key(key.to_owned())
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .radius(6.0)
        .fill(s.bg)
        .border(metrics::BORDER, s.border)
        .role("alert")
        .child(text(message.to_owned()).font(ty::SMALL).color(s.fg).wrap().shrink())
}

fn hairline_rule(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.p.divider).a11y_hidden()
}

fn headroom_color(t: &Theme, remaining: f32) -> Color {
    if remaining > 0.40 {
        t.p.ok.fg
    } else if remaining >= QuotasState::LOW_HEADROOM {
        t.p.warn.fg
    } else {
        t.p.err.fg
    }
}

/// Badge tone for a free-form status ("Enabled", "Not enabled", "Exhausted", …). Matches whole
/// words, and checks negative phrases first so "Not enabled" / "Unavailable" never read as OK.
fn status_tone(status: &str) -> Tone {
    let s = status.trim().to_ascii_lowercase();
    let words: Vec<&str> = s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |k: &str| words.contains(&k);
    let negated = has("not") || has("no") || has("non");
    if ["exhausted", "error", "errored", "blocked", "failed", "failing"].iter().any(|k| has(k)) {
        Tone::Err
    } else if negated
        || ["disabled", "off", "none", "inactive", "unavailable", "paused"].iter().any(|k| has(k))
    {
        Tone::Neutral
    } else if ["enabled", "active", "on", "available", "ok"].iter().any(|k| has(k)) {
        Tone::Ok
    } else {
        Tone::Info
    }
}

/// Brand tint for a provider label; unknown providers get a stable chart series colour.
fn provider_color(t: &Theme, provider: &str) -> Color {
    let lower = provider.to_ascii_lowercase();
    match lower.as_str() {
        "antigravity" => srgb(0x2DD4BF),
        "claude" | "anthropic" => srgb(0xD4A373),
        "codex" | "openai" => srgb(0x10B981),
        "devin" => srgb(0x38BDF8),
        "gemini" | "gemini cli" | "ai studio" => srgb(0x4F7CFF),
        "meta" => srgb(0x3B82F6),
        "vertex" => srgb(0x60A5FA),
        "kimi" | "kimi-ai" => srgb(0xA78BFA),
        "qwen" => srgb(0x8B5CF6),
        "iflow" => srgb(0xF472B6),
        "copilot" | "github-copilot" => srgb(0x94A3B8),
        "xai" | "x-ai" | "grok" => srgb(0xE2E8F0),
        "" => t.p.text_faint,
        _ => {
            let h = lower.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize));
            t.p.chart.series[h % t.p.chart.series.len()]
        }
    }
}

/// Display label for a backend provider / credential type key.
fn provider_label(key: &str) -> String {
    let lower = key.trim().to_ascii_lowercase();
    let known = match lower.as_str() {
        "antigravity" => "Antigravity",
        "claude" | "anthropic" => "Claude",
        "codex" | "openai" => "Codex",
        "devin" => "Devin",
        "gemini" | "gemini-cli" => "Gemini",
        "aistudio" | "ai-studio" => "AI Studio",
        "meta" => "Meta",
        "vertex" => "Vertex",
        "kimi" | "kimi-ai" => "Kimi",
        "qwen" => "Qwen",
        "iflow" => "iFlow",
        "copilot" | "github-copilot" => "Copilot",
        "xai" | "x-ai" | "grok" => "xAI",
        "" | "unknown" => "Other",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    lower
        .split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            ch.next().map(|f| f.to_uppercase().chain(ch).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Element-key-safe, collision-free form of an id (credential names may hold dots and
/// slashes): ASCII letters, digits and `-` pass through; every other byte (including `_`)
/// becomes `_xx` hex, so `a/b` and `a.b` never share a key.
fn slug(id: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(id.len());
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' {
            out.push(b as char);
        } else {
            let _ = write!(out, "_{b:02x}");
        }
    }
    out
}

/// The last [`REQUEST_SLOTS`] outcomes, oldest first, padded at the front with unused slots.
fn request_slots(recent: &[Option<bool>]) -> Vec<Option<bool>> {
    let tail = &recent[recent.len().saturating_sub(REQUEST_SLOTS)..];
    let mut out = vec![None; REQUEST_SLOTS - tail.len()];
    out.extend_from_slice(tail);
    out
}

/// "Refreshes in 3h 45m" within a day, else "11/30, 23:59 · in 1 day".
fn reset_readout(at: i64, now: i64) -> String {
    let delta = at - now;
    if delta <= 0 {
        return "Resetting now".to_owned();
    }
    if delta < 86_400 {
        return format!("Refreshes in {}", api::quotas::format_countdown(delta));
    }
    let days = delta / 86_400;
    format!("{} · in {} day{}", fmt_local(at * 1000, "%-m/%-d, %H:%M"), days, if days == 1 { "" } else { "s" })
}

fn fmt_local(ms: i64, fmt: &str) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(dt) => dt.format(fmt).to_string(),
        None => "--".to_owned(),
    }
}

/// `1.76 KB`, `512 B`, `2.40 MB`.
fn fmt_size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.2} KB", bytes as f64 / 1024.0),
        _ => format!("{:.2} MB", bytes as f64 / 1_048_576.0),
    }
}

// =============================================================================================
// Data: credentials + quota snapshots -> cards
// =============================================================================================

/// Builds (or rebuilds, keeping UI-owned fields) the card for one credential.
fn card_from_item(item: &AuthFileItem, prev: Option<&QuotaCard>) -> QuotaCard {
    let label = item.display_name();
    let account = item.email.clone().or_else(|| item.project_id.clone()).unwrap_or_default();
    let failing = item.unavailable || item.status.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("error"));
    let error = if failing {
        Some(item.status_message.clone().unwrap_or_else(|| "Credential unavailable".to_owned()))
    } else {
        None
    };
    let mut card = QuotaCard {
        id: item.name.clone(),
        provider: provider_label(&item.provider_key()),
        account,
        label,
        filename: item.name.clone(),
        file_size: item.size.map(fmt_size),
        modified_at: item.modified.map(|ms| fmt_local(ms, "%-m/%-d/%Y, %-I:%M:%S %p")),
        success_count: item.success_count.unwrap_or(0),
        failure_count: item.failure_count.unwrap_or(0),
        recent_requests: if !item.recent_request_buckets.is_empty() {
            item.recent_request_buckets
                .iter()
                .rev()
                .take(REQUEST_SLOTS)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|b| {
                    if b.success == 0 && b.failed == 0 {
                        None
                    } else {
                        Some(b.failed == 0)
                    }
                })
                .collect()
        } else {
            Vec::new()
        },
        disabled: item.disabled,
        error,
        ..QuotaCard::default()
    };
    if let Some(prev) = prev {
        card.selected = prev.selected;
        card.models = prev.models.clone();
        card.plan = prev.plan.clone();
        card.extra_usage_status = prev.extra_usage_status.clone();
        card.extra_usage_detail = prev.extra_usage_detail.clone();
        card.groups = prev.groups.clone();
        card.windows = prev.windows.clone();
        if card.recent_requests.is_empty() {
            card.recent_requests = prev.recent_requests.clone();
        }
        // Keep the last quota error alongside the last quota groups; an in-flight fetch had
        // already cleared it and will land its own answer.
        if card.error.is_none() {
            card.error = prev.error.clone().filter(|_| !prev.loading);
        }
    }
    card
}

/// Quota buckets grouped by their plugin group, in first-seen order.
fn groups_from_snapshot(snap: &QuotaSnapshot) -> Vec<QuotaWindowGroup> {
    let mut groups: Vec<QuotaWindowGroup> = Vec::new();
    for b in &snap.buckets {
        let heading = b.group.clone().filter(|g| !g.starts_with("Quota Group "));
        let window = QuotaWindow {
            name: b.label.clone(),
            used: (1.0 - b.remaining_fraction.clamp(0.0, 1.0)) as f32,
            resets_at: b.reset_at_ms.map(|ms| ms / 1000),
            status_text: b.status_text.clone(),
            reset_label: b.reset_label.clone(),
        };
        match groups.iter_mut().find(|g| g.heading == heading) {
            Some(g) => g.windows.push(window),
            None => groups.push(QuotaWindowGroup { heading, windows: vec![window] }),
        }
    }
    // A single group needs no heading of its own unless the plugin named it.
    groups
}

fn apply_snapshot(card: &mut QuotaCard, result: Result<QuotaSnapshot, String>) {
    card.loading = false;
    match result {
        Ok(snap) => {
            card.groups = groups_from_snapshot(&snap);
            card.windows.clear();
            if snap.plan.is_some() {
                card.plan = snap.plan;
            }
            if snap.extra_usage_status.is_some() {
                card.extra_usage_status = snap.extra_usage_status;
            }
            if snap.extra_usage_detail.is_some() {
                card.extra_usage_detail = snap.extra_usage_detail;
            }
            card.error = snap.error;
        }
        Err(err) => card.error = Some(err),
    }
}

/// Recent outcomes for a credential from the Traffic log, oldest first.
fn recent_from_traffic(s: &AppState, card: &QuotaCard) -> Vec<Option<bool>> {
    let mut out: Vec<Option<bool>> = s
        .traffic
        .entries
        .newest()
        .filter(|e| {
            !e.account.is_empty()
                && (e.account == card.filename
                    || e.account == card.label
                    || (!card.account.is_empty() && e.account == card.account))
        })
        .take(REQUEST_SLOTS)
        .map(|e| Some((200..400).contains(&e.status)))
        .collect();
    out.reverse();
    out
}

fn rebuild_timeline(q: &mut QuotasState, now: i64) {
    let mut events: Vec<ResetEvent> = q
        .cards
        .iter()
        .filter(|c| !c.disabled)
        .flat_map(|c| {
            c.all_windows()
                .into_iter()
                .filter_map(|w| w.resets_at.filter(|at| *at > now).map(|at| (c.id.clone(), w.name.clone(), at)))
                .collect::<Vec<_>>()
        })
        .map(|(card_id, window, at)| ResetEvent { card_id, window, at })
        .collect();
    events.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.card_id.cmp(&b.card_id)));
    q.timeline = events;
}

/// Replaces the card list with fresh credentials, keeping per-card UI state.
fn land_credentials(s: &mut AppState, files: &[AuthFileItem], fetching: &[String]) {
    let prev = std::mem::take(&mut s.quotas.cards);
    let mut cards: Vec<QuotaCard> = files
        .iter()
        .map(|f| {
            let mut c = card_from_item(f, prev.iter().find(|p| p.id == f.name));
            let is_fetching = fetching.contains(&f.name);
            c.loading = is_fetching;
            let cred_failing = f.unavailable
                || f.status
                    .as_deref()
                    .is_some_and(|st| st.eq_ignore_ascii_case("error"));
            if is_fetching && !cred_failing {
                c.error = None;
            }
            c
        })
        .collect();
    for c in &mut cards {
        let recent = recent_from_traffic(s, c);
        if !recent.is_empty() {
            c.recent_requests = recent;
        }
    }
    let q = &mut s.quotas;
    q.cards = cards;
    if q.models_modal_card.as_ref().is_some_and(|id| !q.cards.iter().any(|c| &c.id == id)) {
        q.models_modal_card = None;
    }
    if q.confirm_delete_card.as_ref().is_some_and(|id| !q.cards.iter().any(|c| &c.id == id)) {
        q.confirm_delete_card = None;
    }
    if q.provider_tab != "all" && !q.cards.iter().any(|c| c.provider.eq_ignore_ascii_case(&q.provider_tab)) {
        q.provider_tab = "all".to_owned();
    }
}

fn land_quota(s: &mut AppState, name: &str, result: Result<QuotaSnapshot, String>) {
    if let Some(card) = s.quotas.cards.iter_mut().find(|c| c.id == name) {
        apply_snapshot(card, result);
    }
    rebuild_timeline(&mut s.quotas, api::http::now_ms() / 1000);
}

// =============================================================================================
// Actions
// =============================================================================================

/// What every async action needs: the shared client, the revision it belongs to and the handle.
fn session_ctx(s: &AppState) -> Option<(ApiClient, u64, rune::AppHandle<AppState>)> {
    let handle = s.handle.clone()?;
    s.session.connected().then(|| (s.session.client.clone(), s.session.revision, handle))
}

async fn plugin_list(client: &ApiClient) -> Option<PluginList> {
    if client.supports_plugins() { api::plugins::list_plugins(client).await.ok() } else { None }
}

/// Reloads every credential, then fetches fresh quota concurrently for every enabled credential
/// supported by a built-in provider fetcher or a quota plugin.
/// Cards land as soon as the credential list arrives; each card's quota lands as it completes.
pub fn refresh_all_quotas(s: &mut AppState) {
    let Some((client, revision, handle)) = session_ctx(s) else {
        s.quotas.loading = false;
        return;
    };
    s.quotas.loading = true;
    s.quotas.error = None;
    spawn_task(async move {
        let files = match api::quotas::list_credentials(&client).await {
            Ok(files) => files,
            Err(err) => {
                let err = err.to_string();
                handle.update_if(move |s, _| {
                    if !s.session.is_current(revision) {
                        return false;
                    }
                    s.quotas.loading = false;
                    s.quotas.error = Some(format!("Could not load credentials: {err}"));
                    true
                });
                return;
            }
        };
        let needs_plugins = files.iter().any(api::quotas::is_plugin_quota_file);
        let plugins = Arc::new(if needs_plugins { plugin_list(&client).await } else { None });
        let targets: Vec<AuthFileItem> = files
            .iter()
            .filter(|f| !f.disabled && api::quotas::can_fetch_quota(&client, f, plugins.as_ref().as_ref()))
            .cloned()
            .collect();
        let fetching: Vec<String> = targets.iter().map(|f| f.name.clone()).collect();
        let (listed, names) = (files, fetching);
        let total = targets.len();
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            land_credentials(s, &listed, &names);
            if total == 0 {
                let now = api::http::now_ms() / 1000;
                s.quotas.loading = false;
                s.quotas.updated_at = Some(now);
                rebuild_timeline(&mut s.quotas, now);
            }
            true
        });
        if total == 0 {
            return;
        }
        let remaining = Arc::new(AtomicUsize::new(total));
        for file in targets {
            let client = client.clone();
            let handle = handle.clone();
            let plugins = Arc::clone(&plugins);
            let remaining = Arc::clone(&remaining);
            spawn_task(async move {
                if !client.is_current() {
                    return;
                }
                let result = api::quotas::fetch_credential_quota(&client, &file, plugins.as_ref().as_ref())
                    .await
                    .map_err(|e| e.to_string());
                let name = file.name.clone();
                let is_last = remaining.fetch_sub(1, Ordering::SeqCst) == 1;
                handle.update_if(move |s, _| {
                    if !s.session.is_current(revision) {
                        return false;
                    }
                    land_quota(s, &name, result);
                    if is_last {
                        let now = api::http::now_ms() / 1000;
                        s.quotas.loading = false;
                        s.quotas.updated_at = Some(now);
                        rebuild_timeline(&mut s.quotas, now);
                    }
                    true
                });
            });
        }
    });
}

/// Re-reads one credential and fetches its quota (built-in provider or plugin).
pub fn refresh_single_quota(s: &mut AppState, card_id: &str) {
    let Some((client, revision, handle)) = session_ctx(s) else { return };
    let Some(card) = s.quotas.cards.iter_mut().find(|c| c.id == card_id) else { return };
    card.loading = true;
    card.error = None;
    let name = card_id.to_owned();
    spawn_task(async move {
        let result = match api::quotas::get_credential(&client, &name).await {
            Ok(Some(file)) => {
                let plugins = if api::quotas::is_plugin_quota_file(&file) {
                    plugin_list(&client).await
                } else {
                    None
                };
                api::quotas::fetch_credential_quota(&client, &file, plugins.as_ref())
                    .await
                    .map_err(|e| e.to_string())
            }
            Ok(None) => Err("Credential no longer exists.".to_owned()),
            Err(err) => Err(err.to_string()),
        };
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            land_quota(s, &name, result);
            true
        });
    });
}

fn toggle_enabled(s: &mut AppState, card_id: &str) {
    let Some(disabled) = s.quotas.cards.iter().find(|c| c.id == card_id).map(|c| c.disabled) else { return };
    set_enabled(s, card_id, disabled);
}

fn set_selected_enabled(s: &mut AppState, enabled: bool) {
    let ids: Vec<String> = s.quotas.cards.iter().filter(|c| c.selected && c.disabled == enabled).map(|c| c.id.clone()).collect();
    for id in ids {
        set_enabled(s, &id, enabled);
    }
}

/// Optimistic enable/disable; reverts and reports on failure.
fn set_enabled(s: &mut AppState, card_id: &str, enabled: bool) {
    let Some(card) = s.quotas.cards.iter_mut().find(|c| c.id == card_id) else { return };
    let previous = card.disabled;
    card.disabled = !enabled;
    rebuild_timeline(&mut s.quotas, api::http::now_ms() / 1000);
    let Some((client, revision, handle)) = session_ctx(s) else { return };
    let name = card_id.to_owned();
    spawn_task(async move {
        let result = api::providers::toggle_credential_status(&client, &name, !enabled, None).await;
        let err = result.err().map(|e| e.to_string());
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            match err {
                None => s.toast(Tone::Ok, format!("{} {}", name, if enabled { "enabled" } else { "disabled" })),
                Some(err) => {
                    if let Some(card) = s.quotas.cards.iter_mut().find(|c| c.id == name) {
                        card.disabled = previous;
                    }
                    s.toast(Tone::Err, format!("Could not update {name}: {err}"));
                }
            }
            rebuild_timeline(&mut s.quotas, api::http::now_ms() / 1000);
            true
        });
    });
}

fn refresh_credential_tokens(s: &mut AppState, card_id: &str) {
    let Some((client, revision, handle)) = session_ctx(s) else { return };
    let name = card_id.to_owned();
    s.toast(Tone::Info, format!("Refreshing {name}…"));
    spawn_task(async move {
        let err = api::providers::refresh_credential(&client, &name, None).await.err().map(|e| e.to_string());
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            match err {
                None => {
                    s.toast(Tone::Ok, format!("Refreshed {name}"));
                    refresh_single_quota(s, &name);
                }
                Some(err) => s.toast(Tone::Err, format!("Refresh failed for {name}: {err}")),
            }
            true
        });
    });
}

fn download_credential_json(s: &mut AppState, card_id: &str) {
    let Some((client, revision, handle)) = session_ctx(s) else { return };
    let name = card_id.to_owned();
    spawn_task(async move {
        let result = api::providers::download_credential(&client, &name).await.map_err(|e| e.to_string());
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            match result.and_then(|body| save_json_file(&name, &body)) {
                Ok(saved) => s.toast(Tone::Ok, format!("Downloaded {saved}")),
                Err(err) => s.toast(Tone::Err, format!("Download failed: {err}")),
            }
            true
        });
    });
}

fn delete_card(s: &mut AppState, card_id: &str) {
    s.quotas.confirm_delete_card = None;
    let Some((client, revision, handle)) = session_ctx(s) else { return };
    let name = card_id.to_owned();
    spawn_task(async move {
        let result = api::providers::delete_credentials(&client, std::slice::from_ref(&name)).await;
        let err = match result {
            Ok(batch) => batch.failed.into_iter().find(|f| f.name == name).map(|f| f.error),
            Err(e) => Some(e.to_string()),
        };
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            match err {
                None => {
                    s.quotas.cards.retain(|c| c.id != name);
                    if s.quotas.models_modal_card.as_deref() == Some(name.as_str()) {
                        s.quotas.models_modal_card = None;
                    }
                    rebuild_timeline(&mut s.quotas, api::http::now_ms() / 1000);
                    s.toast(Tone::Ok, format!("Deleted {name}"));
                }
                Some(err) => s.toast(Tone::Err, format!("Could not delete {name}: {err}")),
            }
            true
        });
    });
}

fn open_models(s: &mut AppState, card_id: &str) {
    s.quotas.models_modal_card = Some(card_id.to_owned());
    let loaded = s.quotas.cards.iter().any(|c| c.id == card_id && !c.models.is_empty());
    if loaded {
        return;
    }
    let Some((client, revision, handle)) = session_ctx(s) else { return };
    let name = card_id.to_owned();
    spawn_task(async move {
        let result = api::providers::credential_models(&client, &name).await.map_err(|e| e.to_string());
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            match result {
                Ok(models) => {
                    if let Some(card) = s.quotas.cards.iter_mut().find(|c| c.id == name) {
                        card.models = models;
                    }
                }
                Err(err) => s.toast(Tone::Err, format!("Could not load models for {name}: {err}")),
            }
            true
        });
    });
}

/// Hands the credential JSON to the browser as a file download.
#[cfg(target_arch = "wasm32")]
fn save_json_file(name: &str, body: &str) -> Result<String, String> {
    let file = std::path::Path::new(name)
        .file_name()
        .and_then(|f| f.to_str())
        .filter(|f| !f.is_empty())
        .unwrap_or("credential.json")
        .to_owned();
    crate::api::bundle::trigger_browser_download(&file, "application/json", body)?;
    Ok(file)
}

/// Writes the credential JSON to `~/Downloads` (or the working directory), never overwriting.
#[cfg(not(target_arch = "wasm32"))]
fn save_json_file(name: &str, body: &str) -> Result<String, String> {
    use std::path::{Path, PathBuf};
    let dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| PathBuf::from("."));
    let file = Path::new(name).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "credential.json".to_owned());
    let mut path = dir.join(&file);
    if path.exists() {
        let stem = Path::new(&file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        path = dir.join(format!("{stem}-{}.json", api::http::now_ms()));
    }
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

/// Representative cards for the `quotas` snapshot scene and tests (no backend needed).
pub fn seed_demo(s: &mut AppState) {
    let now = api::http::now_ms() / 1000;
    let win = |name: &str, used: f32, reset_in: i64| QuotaWindow {
        name: name.to_owned(),
        used,
        resets_at: Some(now + reset_in),
        status_text: None,
        reset_label: None,
    };
    let recent = |pattern: &str| -> Vec<Option<bool>> {
        pattern.chars().map(|c| match c { '+' => Some(true), '-' => Some(false), _ => None }).collect()
    };
    s.quotas.cards = vec![
        QuotaCard {
            id: "antigravity-dev@example.com.json".into(),
            provider: "Antigravity".into(),
            label: "dev@example.com".into(),
            filename: "antigravity-dev@example.com.json".into(),
            plan: Some("Pro".into()),
            file_size: Some("1.76 KB".into()),
            modified_at: Some("11/29/2026, 11:49:59 AM".into()),
            success_count: 182,
            failure_count: 3,
            recent_requests: recent("..++++++-+++++++++++"),
            groups: vec![
                QuotaWindowGroup {
                    heading: Some("Gemini models".into()),
                    windows: vec![win("5-hour limit", 0.09, 3 * 3600 + 45 * 60), win("Weekly limit", 0.32, 4 * 86_400)],
                },
                QuotaWindowGroup {
                    heading: Some("Claude and GPT models".into()),
                    windows: vec![win("5-hour limit", 0.72, 2 * 3600)],
                },
            ],
            ..QuotaCard::default()
        },
        QuotaCard {
            id: "claude-team@example.com.json".into(),
            provider: "Claude".into(),
            label: "team@example.com".into(),
            filename: "claude-team@example.com.json".into(),
            plan: Some("Max 20x".into()),
            extra_usage_status: Some("Disabled".into()),
            extra_usage_detail: Some("Spent -- / Limit --".into()),
            file_size: Some("2.10 KB".into()),
            modified_at: Some("11/28/2026, 9:12:03 PM".into()),
            success_count: 64,
            failure_count: 9,
            recent_requests: recent("++++-+++--+++++-++++"),
            windows: vec![
                win("5-hour limit", 0.88, 47 * 60),
                win("Weekly limit", 0.41, 2 * 86_400),
                win("Weekly Fable 5 limit", 0.02, 2 * 86_400),
            ],
            ..QuotaCard::default()
        },
        QuotaCard {
            id: "codex-ops.json".into(),
            provider: "Codex".into(),
            label: "ops@example.com".into(),
            filename: "codex-ops.json".into(),
            disabled: true,
            file_size: Some("980 B".into()),
            error: Some("Token expired: refresh the credential.".into()),
            ..QuotaCard::default()
        },
    ];
    rebuild_timeline(&mut s.quotas, now);
    s.quotas.updated_at = Some(now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::QuotaBucket;

    #[test]
    fn demo_scene_renders_cards_and_dialog() {
        let mut rt = crate::app().headless_runtime(crate::WINDOW_SIZE, rune::Env { system_dark: true, scale: 1.0 });
        rt.update(|s, _| {
            s.session.status = crate::state::ConnStatus::Connected;
            s.route = Route::Quotas;
            seed_demo(s);
            s.quotas.models_modal_card = Some("claude-team@example.com.json".into());
            s.quotas.confirm_delete_card = Some("codex-ops.json".into());
        });
        rt.frame(0.0);
        assert!(rt.find("quota-grid").is_some());
        assert!(rt.find(&format!("quota-card-{}", slug("claude-team@example.com.json"))).is_some());
        assert!(rt.find("quota-card-claude-team_40example_2ecom_2ejson").is_some());
        assert!(rt.find(&format!("quota-confirm-{}", slug("codex-ops.json"))).is_some());
        assert!(rt.find("quotas-display-btn").is_some());
        assert!(rt.find("quota-timeline").is_some());
    }

    #[test]
    fn slots_pad_to_twenty_oldest_first() {
        let slots = request_slots(&[Some(true), Some(false)]);
        assert_eq!(slots.len(), REQUEST_SLOTS);
        assert_eq!(&slots[18..], &[Some(true), Some(false)]);
        assert!(slots[..18].iter().all(Option::is_none));
        let many: Vec<Option<bool>> = (0..30).map(|i| Some(i % 2 == 0)).collect();
        assert_eq!(request_slots(&many), many[10..].to_vec());
    }

    #[test]
    fn credentials_and_snapshots_become_cards() {
        let item = AuthFileItem {
            name: "claude-me.json".into(),
            file_type: Some("claude".into()),
            email: Some("me@example.com".into()),
            size: Some(1802),
            success_count: Some(9),
            failure_count: Some(1),
            ..Default::default()
        };
        let mut card = card_from_item(&item, None);
        assert_eq!(card.provider, "Claude");
        assert_eq!(card.label, "me@example.com");
        assert_eq!(card.file_size.as_deref(), Some("1.76 KB"));
        let snap = QuotaSnapshot {
            buckets: vec![
                QuotaBucket { label: "5-hour limit".into(), group: Some("Quota Group 1".into()), remaining_fraction: 0.91, reset_at_ms: Some(4_000_000_000_000), ..Default::default() },
                QuotaBucket { label: "Weekly limit".into(), group: Some("Quota Group 1".into()), remaining_fraction: 0.1, ..Default::default() },
            ],
            ..Default::default()
        };
        apply_snapshot(&mut card, Ok(snap));
        assert_eq!(card.groups.len(), 1);
        assert_eq!(card.groups[0].heading, None);
        assert!((card.headroom() - 0.1).abs() < 1e-6);
        assert!(card.is_problem());

        let mut q = QuotasState { cards: vec![card], ..Default::default() };
        rebuild_timeline(&mut q, 1_000);
        assert_eq!(q.timeline.len(), 1);
        assert_eq!(q.timeline[0].window, "5-hour limit");
    }

    #[test]
    fn labels_and_readouts() {
        assert_eq!(provider_label("gemini-cli"), "Gemini");
        assert_eq!(provider_label("devin"), "Devin");
        assert_eq!(provider_label("meta"), "Meta");
        assert_eq!(provider_label("x-ai"), "xAI");
        assert_eq!(provider_label("grok"), "xAI");
        assert_eq!(provider_label("kimi-ai"), "Kimi");
        assert_eq!(provider_label("my-custom_provider"), "My Custom Provider");
        assert_eq!(fmt_size(512), "512 B");
        assert_eq!(reset_readout(100 + 3 * 3600 + 45 * 60, 100), "Refreshes in 3h 45m");
        assert!(reset_readout(100 + 86_400 + 10, 100).ends_with("· in 1 day"));
        assert_eq!(slug("a/b.json"), "a_2fb_2ejson");
        assert_ne!(slug("a/b"), slug("a.b"));
        assert_ne!(slug("a_b"), slug("a/b"));
        assert_eq!(slug("plain-id42"), "plain-id42");
    }

    #[test]
    fn status_tone_reads_negatives_first() {
        assert_eq!(status_tone("Not enabled"), Tone::Neutral);
        assert_eq!(status_tone("None"), Tone::Neutral);
        assert_eq!(status_tone("Disabled"), Tone::Neutral);
        assert_eq!(status_tone("Off"), Tone::Neutral);
        assert_eq!(status_tone("Enabled"), Tone::Ok);
        assert_eq!(status_tone("On"), Tone::Ok);
        assert_eq!(status_tone("Exhausted"), Tone::Err);
        // Substrings no longer match: "Monthly" contains "on" but is not a status.
        assert_eq!(status_tone("Monthly"), Tone::Info);
    }
}
