# Rune API notes (pinned rev `7e4730f0559b16639bad57ebc3eb5d2bf8b58217`)

Verified reference for Wave 2 view builders. Every pattern here compiles in this crate:
the shell (`src/shell.rs`), the view stubs (`src/views/*.rs`) and the
`views::notes_examples` test module (`src/views/mod.rs`) use them, and `cargo test` builds them.
Source of truth when in doubt: `~/.cargo/git/checkouts/rune-*/7e4730f/crates/rune/README.md`,
`crates/rune-kit/README.md`, and `examples/kit-gallery/src/stories/*.rs`.

## Crates and imports

```rust
use rune::{App, AppSpec, AppHandle, Cx, El, Tx, Key, KeyEvent, TextEdit, ScrollSpec, GrowthSpec,
           Align, Side, Current, Shadow, LiveRegion, Transition, Color, Icon,
           col, row, el, text, icon, spacer, hairline, canvas, canvas_with, text_input};
use rune::shape::{Shape, Path, LineCap, FillRule};        // vector drawing
use rune::tok::TextStyle;                                  // fonts are `TextStyle` values
use rune_kit::{Button, ButtonVariant, IconButton, SegmentedControl, Select, Switch, Checkbox,
               TextInput, TextArea, Field, Dialog, Popover, Placement, Tooltip, Badge, Card,
               Table, Menu, MenuItem, Progress, Spinner, scrim};
use crate::state::*;                                       // AppState, Route, …
use crate::theme::{Theme, Tone, ty, metrics, icons, srgb}; // CPAMC tokens
```

- Rune `Color` is **linear**. Never write raw floats: use `t.p.*` tokens or `theme::srgb(0xRRGGBB)` /
  `theme::srgba(0xRRGGBB, a)`. `color.alpha(a)` and `color.mix(other, t)` exist.
- `rune_kit::Kit` is `t.k`; every kit builder ends in `.build(&t.k)` or, for overlays,
  `.build(&t.k, layer)`.

## View contract (this crate)

```rust
pub fn view(s: &AppState, cx: &mut Cx<AppState>, t: &Theme, layer: &mut Vec<El>) -> El
```

- `t.p` = CPAMC `Palette` (page/surface/raised/overlay/border/text/text_muted/text_faint/accent/
  hover/press, `ok|warn|err|info|neutral: Status{fg,bg,border}`, `chart.{cache_read,input,output,
  cost,p50,p95,grid,axis_text,series[8]}`); `t.p.tone(Tone::Warn)`; `Palette::http_tone(code)`.
- `layer`: overlay content (Select/Popover/Dialog/Tooltip). `shell::view` mounts it with
  `rune_kit::root(base, layer)`.
- Page chrome helpers in `views`: `page(t, key, title, subtitle, Some(toolbar), body)`,
  `card(t, Some("Title"))`, `badge(t, "429", Tone::Warn)`, `stat(t, "Requests", "1.2k", None)`,
  `empty_state(t, title, body)`, `legend_item(t, color, "Input")`, `fmt_count`, `fmt_cost`.
- `cx.system_dark()`, `cx.safe_area()`, `cx.is_reduced_motion()` are the useful `Cx` reads.
- State changes only happen in handlers. `view` must be pure.

## Elements and layout (Taffy flexbox)

```rust
col().key("k").w_full().h_full().gap(12.0).padding(16.0).fill(t.p.surface)
     .radius(metrics::CARD_RADIUS).border(1.0, t.p.border).child(a).child(b)
row().gap(8.0).center_y().justify_between().children(vec_of_els)
el().size(8.0, 8.0).radius(4.0).fill(t.p.ok.fg)          // a box / dot
text("Label").font(ty::BODY).color(t.p.text).truncate()   // also .wrap(), .nowrap(), .truncate_middle()
icon(&icons::USAGE, 16.0).color(t.p.text_muted)
spacer()                                                  // = el().grow(1.0)
hairline(t.p.divider)                                     // 1px rule
```

- Sizes: `.w(f32) .h(f32) .size(w,h) .w_full() .h_full() .w_frac(0.5) .w_fit() .min_w .max_w .min_h .max_h`
- Flex: `.grow(1.0)` (= `flex: 1 1 0`), `.shrink()`, `.center()`, `.center_y()`, `.items_center()`,
  `.items_start()`, `.justify_between()`, `.justify_center()`, `.self_end()`, `.flex_wrap()`
- Grid: `.equal_columns(n)`, `.auto_fit_columns(min_w)` (responsive card grids).
- Spacing: `.padding .px .py .pt .pr .pb .pl .gap .mx .my .mt .mb`
- Positioning: `.absolute(left, top)`, `.pin(Some(l), Some(t), Some(r), Some(b))`,
  `.anchored("key", Side::Top, Align::Start, 8.0)` (overlay next to a keyed element).
- Visuals: `.fill .border(w,c) .border_sides([t,r,b,l], c) .border_dash(dash,gap) .radius
  .corners([tl,tr,br,bl]) .shadow(y, blur, c) .box_shadow(Shadow{..}) .opacity
  .linear_gradient(angle_rad, [(0.0,c1),(1.0,c2)]) .gradient(top,bottom) .clip_soft(0.0)`
- Every element is `display:flex; position:relative; flex-shrink:0`. **Gotchas**:
  - A `.grow(1.0)` scroll viewport needs a bounded ancestor height, and **every column between
    the bounded ancestor and the viewport needs `.min_h(0.0)`** (else it never scrolls).
  - Long text in a row needs `.truncate()` (or `.shrink()`/`.min_w(0.0)`) to shrink.
  - Keys are one namespace and rune-kit keys its parts (`label`, `icon`, `value`…): prefix
    app keys (`usage-chart`, `traffic-row-42`).
  - `display:none` doesn't exist: omit the element instead.

## Events and handlers

```rust
.on_press(|s: &mut AppState| s.rail_collapsed ^= true)
.on_press_tx(|s: &mut AppState, tx: &mut Tx| { s.x = 1; tx.focus("field-key", true); })
.on_double_press(|s: &mut AppState| ..)
.on_secondary_press(|s: &mut AppState, at: rune::PointerPress, tx: &mut Tx| ..)  // context menu
.on_hover_change(|s: &mut AppState, hovered: bool, tx: &mut Tx| ..)
.on_pointer_move_local(|s: &mut AppState, e: rune::PointerEvent, tx: &mut Tx| ..) // chart crosshair
.on_drag(|s: &mut AppState, d: &mut rune::Drag, tx: &mut Tx| ..)
.on_key(|s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| -> bool { matches!(ev.key, Key::Escape) })
```

- Handlers are `Fn + 'static`: capture `Copy` values with `move` (`let route = r; move |s| s.navigate(route)`).
- Interactive custom elements: add `.role("button"|"link"|"tab"|"option") .label("…")
  .focusable(true) .hover(t.p.hover) .press(t.p.press)`; `.current(Current::Page)` for the active
  nav item, `.expanded(bool)` for disclosure triggers, `.help("tooltip")` for hover help,
  `.disabled(bool)`, `.a11y_hidden()` for decoration.
- `Tx` useful calls: `focus(key, ring)`, `focus_when_shown(key, ring)`, `scroll_into_view(key)`,
  `scroll_to_bottom(key)`, `copy(text)`, `announce(text, LiveRegion::Polite)`, `open_url(url)`,
  `wake_after(Duration)`, `instant()` (no animation for this change), `request_poll()`.
- Global keys: `AppSpec::on_key` → `shell::on_key` (⌘K/Ctrl+K palette, ⌘B rail, Esc closes).
  `ev.is_command('k')` matches ⌘K on macOS and Ctrl+K elsewhere.

## rune-kit components (verified signatures)

```rust
Button::new("Apply").icon(&icons::PLUS).variant(ButtonVariant::Contrast)   // Neutral|Danger|Warning|Outline|Contrast|Submit|Ghost|GhostMuted|GhostFaint|Loading
    .disabled(b).on_press(|s: &mut AppState| ..).build(&t.k).key("apply")
IconButton::new(&icons::REFRESH).label("Refresh").on_press_tx(|s, tx| ..).build(&t.k)
SegmentedControl::new(&["24h","7d"], Some(i)).fit().label("Range")       // .fit(): no truncation
    .on_pick(|s: &mut AppState, i: usize, _: &mut Tx| ..).build(&t.k)    // .as_tabs() for tab strips
Switch::new(on).label("Overlay").on_toggle(|s: &mut AppState| ..).build(&t.k)
TextInput::new(&s.traffic.search).label("Search").placeholder("…").width(None)   // default width 280
    .leading_icon(&icons::SEARCH).secure().invalid(b)
    .on_edit(|s: &mut AppState| &mut s.traffic.search)                  // REQUIRED to make it editable
    .on_change(|s: &mut AppState, tx: &mut Tx| ..).on_submit(|s, tx| ..).build(&t.k)
Field::new().label("Host").control(text_input_el).suffix("help / error").build(&t.k)
Select::new("provider", &OPTIONS).current(Some("claude")).open(s.flag)
    .on_toggle(|s: &mut AppState| ..).on_close(|s: &mut AppState| ..)
    .on_choose(|s: &mut AppState, v: &str, _: &mut Tx| ..).build(&t.k, layer)   // returns trigger
Popover::new("about").trigger(el).open(b).placement(Placement::TopStart).gutter(8.0)
    .child(content).on_close(|s: &mut AppState| ..).build(&t.k, layer)           // returns trigger
Dialog::new("key", "Title").open(true).width(520.0).fit().click_outside(true)    // .fit(): else fixed 368pt tall
    .on_close(|s: &mut AppState| ..).child(body).build(&t.k, layer)              // returns ()
```

`TextEdit` fields live in state (`rune::TextEdit::new("")`; read `.text`); `TextEdit` is not
serde. Kit overlays need the `layer` passed down from `shell::view`.

## Scrolling and long lists

```rust
col().key("log-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
    .scroll_edge_fade(12.0).child(content)
// Huge lists (Traffic log): virtual rows inside the scroll viewport.
let t = t.clone();                                  // build closure is 'static: move owned data in
col().key("log-rows").w_full().growth(GrowthSpec::default())
    .virtual_rows(count, 32.0,
        |_: &AppState, i| std::borrow::Cow::Owned(format!("log-{i}")),
        move |s: &AppState, i| row().h(32.0)/* … */)
```

`ScrollSpec { stick_bottom: true }` follows the tail. Rows need unique keys and internal padding
(no margins/stack gaps). `.scroll_x()` / `.scroll_xy()` for wide tables.

## Custom drawing (charts, sparklines, meters)

```rust
canvas_with(move |[w, h], _scale| {                 // rebuilt from the laid-out size
    Shape::new()
        .line([0.0, h], [w, h], 1.0, LineCap::Butt, grid)
        .rect([x, y, bw, bh], color)
        .rounded_rect([x, y, bw, bh], 2.0, color)
        .stroke(vec![[0.0, h], [w * 0.5, 0.0]], 1.5, line_color)            // polyline
        .stroke_path(&Path::new().move_to(a).cubic_to(c1, c2, b), 1.5, LineCap::Round, c)
        .fill(vec![[0.0, h], [w, 0.0], [w, h]], area_color)                  // polygon
        .fill_svg("M0 0 L10 10 Z", c)                                        // SVG path data
}).key("usage-chart").w_full().h(200.0)
canvas(shape.view_box(100.0, 40.0))                 // fixed shape stretched to the element
```

Shapes are vector (no atlas), so redraw every frame is fine. `Shape::trimmed(start, end)` and
`drawn(t)` animate strokes. For hit-testing a chart, put `.on_pointer_move_local` on the canvas
element and map `e` x to a bucket in state (`UsageState::hover_bucket`).

## Animation

Layout, colour and presence animate automatically after the first frame (springs). Opt-in:
`.transition(Transition::default())` (enter/exit), `.motion(spring)`, `.press_scale(0.97)`,
`tx.instant()` to land a change without motion. Reduced motion is honoured by Rune.

## Async data (Builder #2's `crate::api`)

- `AppState.handle: Option<AppHandle<AppState>>` is set by `lib::app()`.
- Web: `wasm_bindgen_futures::spawn_local(async move { let r = api_call().await;
  handle.update_if(move |s, tx| { if !s.session.is_current(rev) { return false; } …; true }) })`.
- Native: `tokio`/`reqwest` on a worker, then the same `handle.update_if` (closure must be `Send`).
- **Always** capture `s.session.revision` before the request and drop stale answers
  (`Session::is_current`). Logout/connect bump it.
- Login: install the connect implementation with
  `views::login::CONNECT_HOOK.set(|s, revision, tx| { … })` and finish with
  `s.finish_connect(revision, Ok(ConnectInfo{..}))` from `update_if`.
- Toasts: `s.toast(Tone::Ok, "Saved")` (auto-expire via `shell::poll`).

## Running and checking

```sh
cargo check && cargo check --target wasm32-unknown-unknown
cargo test                                         # unit + headless Runtime tests
cargo run -- --snap /tmp/usage.png --scene usage --settle --scale 1   # headless PNG (debug builds)
cargo run -- --tree /tmp/tree.json --scene traffic                     # element tree JSON
web/build-web.sh                                   # target/web + dist-rune/management.html
```

Scenes: `login usage traffic quotas routing settings about palette collapsed light`
(`lib::SCENES`; add your own). Headless tests:
`app().headless_runtime(WINDOW_SIZE, Env{system_dark:true, scale:1.0})`, then `rt.update(..)`,
`rt.frame(0.0)`, `rt.find("key")`, `rt.pointer_down/up(x,y)`, `rt.state`.
