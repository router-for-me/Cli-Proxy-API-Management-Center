//! The main-canvas views. Each module exposes
//!
//! ```ignore
//! pub fn view(s: &AppState, cx: &mut Cx<AppState>, t: &Theme, layer: &mut Vec<El>) -> El
//! ```
//!
//! `t` is the resolved [`Theme`] (CPAMC palette `t.p` + rune-kit `t.k`); `layer` collects
//! overlay content (popovers, selects, dialogs) that `rune_kit::root` mounts above the page.
//! The helpers below give every view the same page chrome, cards, badges and empty states.

pub mod about;
pub mod login;
pub mod quotas;
pub mod routing;
pub mod settings;
pub mod traffic;
pub mod usage;

use rune::{El, ScrollSpec, col, el, row, text};

use crate::theme::{Theme, Tone, metrics, ty};

/// Standard page: a header (title, subtitle, right-aligned toolbar) above a vertically
/// scrolling body. `key` scopes the page's element keys (`{key}/…`).
pub fn page(t: &Theme, key: &str, title: &str, subtitle: &str, toolbar: Option<El>, body: El) -> El {
    let p = &t.p;
    let mut header = row()
        .key("page-header")
        .w_full()
        .px(metrics::PAGE_PAD)
        .pt(20.0)
        .pb(16.0)
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text(title.to_owned()).font(ty::PAGE_TITLE).color(p.text).role("heading").level(1))
                .child(text(subtitle.to_owned()).font(ty::SMALL).color(p.text_muted).truncate()),
        );
    if let Some(toolbar) = toolbar {
        header = header.child(toolbar);
    }
    col()
        .key(key.to_owned())
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(
            col()
                .key("page-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .scroll_edge_fade(12.0)
                .child(col().w_full().px(metrics::PAGE_PAD).pb(metrics::PAGE_PAD).gap(metrics::GAP).child(body)),
        )
}

/// A bordered surface card with an optional title row.
pub fn card(t: &Theme, title: Option<&str>) -> El {
    let p = &t.p;
    let mut c = col()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border);
    if let Some(title) = title {
        c = c.child(text(title.to_owned()).font(ty::TITLE).color(p.text));
    }
    c
}

/// A small status pill ("12/m", "⚠ 2", "429", "OK").
pub fn badge(t: &Theme, label: impl Into<String>, tone: Tone) -> El {
    let s = t.p.tone(tone);
    el().h(18.0)
        .px(6.0)
        .center()
        .radius(9.0)
        .fill(s.bg)
        .border(metrics::BORDER, s.border)
        .child(text(label.into()).font(ty::BADGE).color(s.fg).nowrap())
}

/// A KPI tile: caption, big number, optional delta/sub-line.
pub fn stat(t: &Theme, caption: &str, value: impl Into<String>, sub: Option<String>) -> El {
    let p = &t.p;
    let mut c = col()
        .grow(1.0)
        .min_w(140.0)
        .padding(14.0)
        .gap(4.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, p.border)
        .child(text(caption.to_owned()).font(ty::CAPTION).color(p.text_muted))
        .child(text(value.into()).font(ty::METRIC).color(p.text));
    if let Some(sub) = sub {
        c = c.child(text(sub).font(ty::SMALL).color(p.text_faint));
    }
    c
}

/// A centered placeholder for empty or not-yet-built sections.
pub fn empty_state(t: &Theme, title: &str, body: &str) -> El {
    let p = &t.p;
    col()
        .w_full()
        .py(40.0)
        .px(24.0)
        .gap(6.0)
        .items_center()
        .radius(metrics::CARD_RADIUS)
        .border(metrics::BORDER, p.border)
        .border_dash(4.0, 4.0)
        .child(text(title.to_owned()).font(ty::TITLE).color(p.text_muted))
        .child(text(body.to_owned()).font(ty::SMALL).color(p.text_faint).wrap().align(rune::Align::Center))
}

/// A colour swatch + label, for chart legends.
pub fn legend_item(t: &Theme, color: rune::Color, label: &str) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(2.0).fill(color))
        .child(text(label.to_owned()).font(ty::SMALL).color(t.p.text_muted))
}

/// Formats token counts: 950, 12.4k, 3.1M.
pub fn fmt_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}B", n as f64 / 1e9),
    }
}

/// Formats USD cost: $0.0042, $1.23, $1,234.
pub fn fmt_cost(c: f64) -> String {
    if c < 0.01 && c > 0.0 {
        format!("${c:.4}")
    } else if c < 1000.0 {
        format!("${c:.2}")
    } else {
        format!("${:.0}", c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_costs_format_compactly() {
        assert_eq!(fmt_count(950), "950");
        assert_eq!(fmt_count(12_400), "12.4k");
        assert_eq!(fmt_count(3_100_000), "3.1M");
        assert_eq!(fmt_cost(0.0042), "$0.0042");
        assert_eq!(fmt_cost(1.234), "$1.23");
    }
}

/// Every snippet in `RUNE_API_NOTES.md` lives here so `cargo test` keeps the notes honest.
#[cfg(test)]
#[allow(dead_code)]
mod notes_examples {
    use std::borrow::Cow;

    use rune::shape::{LineCap, Path, Shape};
    use rune::{Align, Cx, El, GrowthSpec, ScrollSpec, Side, Tx, canvas_with, col, el, icon, row, text};
    use rune_kit::{Button, ButtonVariant, IconButton, Select, Switch, TextInput};

    use crate::state::{AppState, LogEntry};
    use crate::theme::{Theme, Tone, icons, ty};

    // 1. A view function: read state, return an element tree.
    pub fn view(s: &AppState, _cx: &mut Cx<AppState>, t: &Theme, layer: &mut Vec<El>) -> El {
        let p = &t.p;
        col()
            .key("example")
            .w_full()
            .gap(12.0)
            .child(text("Title").font(ty::TITLE).color(p.text))
            .child(buttons(t))
            .child(select(s, t, layer))
            .child(bars_chart(t, vec![3.0, 5.0, 2.0]))
            .child(log_list(s, t))
    }

    // 2. Buttons and handlers: `on_press` gets `&mut AppState`; `_tx` variants also get `&mut Tx`.
    fn buttons(t: &Theme) -> El {
        row()
            .gap(8.0)
            .child(Button::new("Refresh").icon(&icons::REFRESH).variant(ButtonVariant::Neutral)
                .on_press(|s: &mut AppState| s.usage.loading = true).build(&t.k).key("refresh"))
            .child(IconButton::new(&icons::DOWNLOAD).label("Export")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| { s.usage.tray_open = true; tx.focus("export-name", true); })
                .build(&t.k))
            .child(Switch::new(true).label("Overlay").on_toggle(|s: &mut AppState| s.usage.overlay_imported ^= true).build(&t.k))
            // A hand-made pressable row with hover/press tints.
            .child(el().key("custom").role("button").label("Custom").focusable(true)
                .h(28.0).px(10.0).center().radius(6.0).fill(t.p.raised).hover(t.p.hover).press(t.p.press)
                .child(icon(&icons::PLUS, 14.0).color(t.p.text_muted))
                .on_press(|s: &mut AppState| s.toast(Tone::Ok, "Pressed")))
    }

    // 3. Overlays (Select, Popover, Dialog) push content into `layer` and return their trigger.
    fn select(s: &AppState, t: &Theme, layer: &mut Vec<El>) -> El {
        const OPTIONS: [&str; 3] = ["openai", "claude", "gemini"];
        Select::new("provider-select", &OPTIONS)
            .current(Some("claude"))
            .open(s.about_open)
            .on_toggle(|s: &mut AppState| s.about_open = !s.about_open)
            .on_close(|s: &mut AppState| s.about_open = false)
            .on_choose(|s: &mut AppState, v: &str, _: &mut Tx| s.toast(Tone::Info, format!("picked {v}")))
            .build(&t.k, layer)
    }

    // 4. Text field bound to a `TextEdit` in state.
    fn field(s: &AppState, t: &Theme) -> El {
        TextInput::new(&s.traffic.search)
            .label("Search")
            .placeholder("Search…")
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.traffic.search)
            .on_submit(|_s: &mut AppState, _tx: &mut Tx| {})
            .build(&t.k)
    }

    // 5. Custom drawing: `canvas_with` builds a `Shape` from the laid-out size every frame.
    fn bars_chart(t: &Theme, values: Vec<f32>) -> El {
        let (bar, grid) = (t.p.chart.input, t.p.chart.grid);
        canvas_with(move |[w, h], _scale| {
            let max = values.iter().copied().fold(1.0, f32::max);
            let step = w / values.len().max(1) as f32;
            let mut shape = Shape::new().line([0.0, h - 0.5], [w, h - 0.5], 1.0, LineCap::Butt, grid);
            for (i, v) in values.iter().enumerate() {
                let bh = h * v / max;
                shape = shape.rounded_rect([i as f32 * step + 2.0, h - bh, step - 4.0, bh], 2.0, bar);
            }
            let line = Path::new().move_to([0.0, h]).line_to([w, 0.0]);
            shape.stroke_path(&line, 1.5, LineCap::Round, t_cost())
        })
        .key("bars")
        .w_full()
        .h(160.0)
    }
    fn t_cost() -> rune::Color { crate::theme::srgb(0xfbbf24) }

    // 6. Long lists: virtual rows inside a bounded scroll viewport. The build closure is
    //    `'static`, so move owned data (a cloned Theme) into it.
    fn log_list(s: &AppState, t: &Theme) -> El {
        let ids: Vec<u64> = s.traffic.visible().map(|e| e.id).collect();
        let count = ids.len();
        let t = t.clone();
        let rows = col()
            .key("log-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                32.0,
                move |_: &AppState, i| Cow::Owned(format!("log-{i}")),
                move |s: &AppState, i| {
                    let e: Option<&LogEntry> = s.traffic.visible().nth(i);
                    row().w_full().h(32.0).px(8.0).center_y()
                        .child(text(e.map(|e| e.path.clone()).unwrap_or_default()).font(ty::MONO).color(t.p.text).truncate())
                },
            );
        col().key("log-scroll").w_full().h(400.0).min_h(0.0).scroll(ScrollSpec::default()).child(rows)
    }

    // 7. Anchored overlay without rune-kit: position next to a keyed element.
    fn tooltip_like(t: &Theme) -> El {
        el().anchored("rail-status", Side::Top, Align::Start, 8.0).padding(8.0).radius(6.0)
            .fill(t.p.raised).child(text("hi").font(ty::SMALL).color(t.p.text))
    }


    // 8. The full import list from the notes, plus pointer handlers and more shape calls.
    #[allow(unused_imports)]
    use rune::{App, AppHandle, AppSpec, Color, Current, Icon, Key, KeyEvent, LiveRegion, Shadow,
               TextEdit, Transition, canvas, hairline, spacer, text_input};
    #[allow(unused_imports)]
    use rune::shape::FillRule;
    #[allow(unused_imports)]
    use rune::tok::TextStyle;
    #[allow(unused_imports)]
    use rune_kit::{Badge, Card, Checkbox, Dialog, Field, Menu, MenuItem, Placement, Popover,
                   Progress, SegmentedControl, Spinner, Table, TextArea, Tooltip, scrim};

    fn interactive_chart(t: &Theme) -> El {
        let c = t.p.chart.output;
        canvas_with(move |[w, h], _| {
            Shape::new()
                .rect([0.0, 0.0, w, 1.0], c)
                .stroke(vec![[0.0, h], [w * 0.5, 0.0]], 1.5, c)
                .fill(vec![[0.0, h], [w, 0.0], [w, h]], c.alpha(0.2))
                .fill_svg("M0 0 L10 10 L0 10 Z", c)
        })
        .w_full()
        .h(120.0)
        .on_pointer_move_local(|s: &mut AppState, e: rune::PointerEvent, _: &mut Tx| {
            let _ = e;
            s.usage.hover_bucket = Some(0);
        })
        .on_secondary_press(|s: &mut AppState, _at: rune::PointerPress, _: &mut Tx| s.about_open = true)
        .on_hover_change(|s: &mut AppState, hovered: bool, _: &mut Tx| if !hovered { s.usage.hover_bucket = None })
        .press_scale(0.98)
        .transition(Transition::default())
    }

    fn fixed_shape() -> El {
        canvas(Shape::new().rect([0.0, 0.0, 100.0, 40.0], Color::WHITE).view_box(100.0, 40.0)).size(100.0, 40.0)
    }

    fn reads(cx: &mut Cx<AppState>) -> bool {
        cx.system_dark() && cx.is_reduced_motion()
    }

    #[test]
    fn examples_build() {
        let t = Theme::new(crate::theme::ThemeMode::Dark, true);
        let s = AppState::default();
        let _ = field(&s, &t);
        let _ = tooltip_like(&t);
        let _ = bars_chart(&t, vec![1.0]);
        let _ = interactive_chart(&t);
        let _ = fixed_shape();
    }
}
