//! CPAMC design tokens for the Rune UI: one neutral dark palette and one light palette matching
//! the approved wireframe, semantic chart colours, status badge colours, type and metrics, plus
//! the `rune_kit::Kit` derived from them so kit components (buttons, inputs, popovers, toasts)
//! sit on the same surfaces.
//!
//! Colours are authored as sRGB hex (as the wireframe and the React app's SCSS tokens are) and
//! converted to Rune's linear [`Color`] once, when the theme is built.

use rune::shape::{LineCap, Shape};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Icon};
use rune_kit::{Kit, PaletteSeed};

/// Which appearance the app draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Follow the OS / browser `prefers-color-scheme`.
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light];

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub fn from_slug(slug: &str) -> Option<ThemeMode> {
        ThemeMode::ALL.into_iter().find(|m| m.slug() == slug)
    }

    /// Resolves `System` against the window's appearance.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            ThemeMode::System => system_dark,
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
        }
    }
}

/// `0xRRGGBB` (sRGB) to Rune's linear [`Color`].
pub fn srgb(rgb: u32) -> Color {
    srgba(rgb, 1.0)
}

/// `0xRRGGBB` (sRGB) plus straight alpha to Rune's linear [`Color`].
pub fn srgba(rgb: u32, a: f32) -> Color {
    let ch = |shift: u32| {
        let c = ((rgb >> shift) & 0xff) as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Color { r: ch(16), g: ch(8), b: ch(0), a }
}

/// One semantic status: ink for text/dots, a tinted fill for badge backgrounds and a border.
#[derive(Clone, Copy, Debug)]
pub struct Status {
    pub fg: Color,
    pub bg: Color,
    pub border: Color,
}

/// The kinds of status badge the UI shows (HTTP classes, quota headroom, toasts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    Ok,
    Warn,
    Err,
    #[default]
    Info,
    Neutral,
}

/// Series colours shared by every chart, legend and table swatch.
#[derive(Clone, Copy, Debug)]
pub struct ChartColors {
    pub cache_read: Color,
    pub input: Color,
    pub output: Color,
    pub cost: Color,
    pub p50: Color,
    pub p95: Color,
    /// Gridlines and axis ticks.
    pub grid: Color,
    pub axis_text: Color,
    /// Categorical colours for group-by breakdowns (clients, providers, models, accounts).
    pub series: [Color; 8],
}

/// Every colour the CPAMC UI paints. Views read these instead of hard-coding colours.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    /// Window background behind everything (`#0d0f12` dark).
    pub page: Color,
    /// Rail, cards, panels (`#14171d` dark).
    pub surface: Color,
    /// Raised rows, inputs, hovered cards, popovers (`#1a1d24` dark).
    pub raised: Color,
    /// Highest layer: selected nav item, active segment, menus over raised.
    pub overlay: Color,
    /// Crisp 1 px borders.
    pub border: Color,
    pub border_strong: Color,
    pub divider: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub accent_text: Color,
    /// Ink drawn on top of `accent`.
    pub on_accent: Color,
    pub hover: Color,
    pub press: Color,
    pub focus: Color,
    pub scrim: Color,
    pub shadow: Color,
    pub ok: Status,
    pub warn: Status,
    pub err: Status,
    pub info: Status,
    pub neutral: Status,
    pub chart: ChartColors,
}

impl Palette {
    pub fn tone(&self, tone: Tone) -> Status {
        match tone {
            Tone::Ok => self.ok,
            Tone::Warn => self.warn,
            Tone::Err => self.err,
            Tone::Info => self.info,
            Tone::Neutral => self.neutral,
        }
    }

    /// The tone for an HTTP status code (2xx ok, 429 warn, 4xx/5xx err).
    pub fn http_tone(code: u16) -> Tone {
        match code {
            200..=399 => Tone::Ok,
            429 => Tone::Warn,
            400..=599 => Tone::Err,
            _ => Tone::Neutral,
        }
    }
}

fn status(fg: u32, dark: bool) -> Status {
    Status {
        fg: srgb(fg),
        bg: srgba(fg, if dark { 0.14 } else { 0.12 }),
        border: srgba(fg, if dark { 0.32 } else { 0.30 }),
    }
}

pub fn dark_palette() -> Palette {
    Palette {
        dark: true,
        page: srgb(0x0d0f12),
        surface: srgb(0x14171d),
        raised: srgb(0x1a1d24),
        overlay: srgb(0x22262f),
        border: srgb(0x262a33),
        border_strong: srgb(0x343944),
        divider: srgb(0x1f232b),
        text: srgb(0xe7e9ee),
        text_muted: srgb(0x9aa1ad),
        text_faint: srgb(0x6b7280),
        accent: srgb(0x5b8cff),
        accent_soft: srgba(0x5b8cff, 0.16),
        accent_text: srgb(0x8fb0ff),
        on_accent: srgb(0xffffff),
        hover: srgba(0xffffff, 0.04),
        press: srgba(0xffffff, 0.07),
        focus: srgb(0x5b8cff),
        scrim: srgba(0x000000, 0.55),
        shadow: srgba(0x000000, 0.45),
        ok: status(0x34d399, true),
        warn: status(0xfbbf24, true),
        err: status(0xf87171, true),
        info: status(0x60a5fa, true),
        neutral: status(0x9aa1ad, true),
        chart: ChartColors {
            cache_read: srgb(0x38bdf8),
            input: srgb(0x818cf8),
            output: srgb(0x34d399),
            cost: srgb(0xfbbf24),
            p50: srgb(0xa78bfa),
            p95: srgb(0xf472b6),
            grid: srgb(0x1f232b),
            axis_text: srgb(0x6b7280),
            series: [
                srgb(0x5b8cff),
                srgb(0x34d399),
                srgb(0xfbbf24),
                srgb(0xf472b6),
                srgb(0x38bdf8),
                srgb(0xa78bfa),
                srgb(0xfb923c),
                srgb(0x94a3b8),
            ],
        },
    }
}

pub fn light_palette() -> Palette {
    Palette {
        dark: false,
        page: srgb(0xf5f6f8),
        surface: srgb(0xffffff),
        raised: srgb(0xf0f2f5),
        overlay: srgb(0xe8ebf0),
        border: srgb(0xe2e5ea),
        border_strong: srgb(0xcfd4dc),
        divider: srgb(0xeceef2),
        text: srgb(0x111318),
        text_muted: srgb(0x5b6270),
        text_faint: srgb(0x8a909c),
        accent: srgb(0x2f6bff),
        accent_soft: srgba(0x2f6bff, 0.10),
        accent_text: srgb(0x2459d6),
        on_accent: srgb(0xffffff),
        hover: srgba(0x111318, 0.04),
        press: srgba(0x111318, 0.08),
        focus: srgb(0x2f6bff),
        scrim: srgba(0x0b0d10, 0.30),
        shadow: srgba(0x0b0d10, 0.14),
        ok: status(0x059669, false),
        warn: status(0xd97706, false),
        err: status(0xdc2626, false),
        info: status(0x2563eb, false),
        neutral: status(0x5b6270, false),
        chart: ChartColors {
            cache_read: srgb(0x0ea5e9),
            input: srgb(0x6366f1),
            output: srgb(0x10b981),
            cost: srgb(0xd97706),
            p50: srgb(0x8b5cf6),
            p95: srgb(0xdb2777),
            grid: srgb(0xeceef2),
            axis_text: srgb(0x8a909c),
            series: [
                srgb(0x2f6bff),
                srgb(0x10b981),
                srgb(0xd97706),
                srgb(0xdb2777),
                srgb(0x0ea5e9),
                srgb(0x8b5cf6),
                srgb(0xea580c),
                srgb(0x64748b),
            ],
        },
    }
}

pub fn palette(dark: bool) -> Palette {
    if dark { dark_palette() } else { light_palette() }
}

/// Text styles. Inter is Rune's embedded sans; mono falls back to IBM Plex Mono on web and
/// `ui-monospace` natively.
pub mod ty {
    use super::TextStyle;
    pub const BRAND: TextStyle = TextStyle::new(14.0, 700.0).tracking(0.2);
    pub const PAGE_TITLE: TextStyle = TextStyle::new(18.0, 600.0);
    pub const SECTION: TextStyle = TextStyle::new(10.5, 600.0).tracking(0.8);
    pub const TITLE: TextStyle = TextStyle::new(13.0, 600.0);
    pub const BODY: TextStyle = TextStyle::new(13.0, 400.0);
    pub const BODY_MEDIUM: TextStyle = TextStyle::new(13.0, 500.0);
    pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
    pub const SMALL: TextStyle = TextStyle::new(11.5, 400.0);
    pub const CAPTION: TextStyle = TextStyle::new(11.0, 500.0);
    pub const BADGE: TextStyle = TextStyle::new(10.5, 600.0).features("'tnum' 1");
    /// Big KPI numbers: tabular figures so counters don't jitter.
    pub const METRIC: TextStyle = TextStyle::new(22.0, 600.0).features("'tnum' 1");
    pub const NUM: TextStyle = TextStyle::new(12.0, 500.0).features("'tnum' 1");
    pub const MONO: TextStyle = TextStyle::new(12.0, 400.0).mono();
    pub const MONO_SMALL: TextStyle = TextStyle::new(11.0, 400.0).mono();
}

/// Layout metrics shared by the shell and the views.
pub mod metrics {
    pub const RAIL_W: f32 = 232.0;
    pub const RAIL_W_COLLAPSED: f32 = 60.0;
    pub const NAV_ROW_H: f32 = 34.0;
    pub const PAGE_PAD: f32 = 24.0;
    pub const CARD_RADIUS: f32 = 10.0;
    pub const CONTROL_RADIUS: f32 = 7.0;
    pub const GAP: f32 = 12.0;
    pub const BORDER: f32 = 1.0;
}

/// The resolved theme a view builds with: CPAMC's palette plus the matching rune-kit `Kit`.
#[derive(Clone)]
pub struct Theme {
    pub mode: ThemeMode,
    pub dark: bool,
    pub p: Palette,
    pub k: Kit,
}

impl Theme {
    pub fn new(mode: ThemeMode, system_dark: bool) -> Theme {
        let dark = mode.is_dark(system_dark);
        let p = palette(dark);
        Theme { mode, dark, p, k: kit(&p) }
    }

    /// The theme for this frame, following the window's appearance when `mode` is `System`.
    pub fn for_cx<S>(mode: ThemeMode, cx: &Cx<S>) -> Theme {
        Theme::new(mode, cx.system_dark())
    }
}

/// A rune-kit `Kit` whose surfaces, borders, ink and status colours are CPAMC's.
pub fn kit(p: &Palette) -> Kit {
    let mut k = Kit::from_palette(PaletteSeed { bg: p.page, fg: p.text, accent: p.accent });
    let c = &mut k.c;
    c.page = p.page;
    c.bg_base = p.page;
    c.layer_01 = p.surface;
    c.layer_02 = p.raised;
    c.layer_03 = p.overlay;
    c.surface_base = p.surface;
    c.surface_raised = p.raised;
    c.surface_float = p.raised;
    c.text_base = p.text;
    c.text_muted = p.text_muted;
    c.text_faint = p.text_faint;
    c.border_base = p.border;
    c.border_strong = p.border_strong;
    c.border_focus = p.focus;
    k.radius.sm = 6.0;
    k.radius.md = metrics::CONTROL_RADIUS;
    k.radius.lg = metrics::CARD_RADIUS;
    k
}

/// Navigation and action icons (24-unit viewBox, stroked with `currentColor`). Drawn with
/// `rune::icon(&icons::USAGE, 16.0).color(..)`.
pub mod icons {
    use super::Icon;

    const STROKE: &str = r#"fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round""#;

    macro_rules! icon {
        ($name:ident, $id:literal, $body:literal) => {
            pub static $name: Icon = Icon { name: $id, view: 24.0, body: $body };
        };
    }

    // Kept as literals (not `concat!` with STROKE) so each body is one readable SVG fragment.
    icon!(USAGE, "cpamc-usage", r#"<path d="M4 20V10M10 20V4M16 20v-7M22 20H2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(TRAFFIC, "cpamc-traffic", r#"<path d="M3 12h4l3-8 4 16 3-8h4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(QUOTAS, "cpamc-quotas", r#"<path d="M4.5 17a8.5 8.5 0 1 1 15 0" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M12 13l4-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="13" r="1.4" fill="currentColor"/>"#);
    icon!(ROUTING, "cpamc-routing", r#"<circle cx="6" cy="6" r="2.2" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="6" cy="18" r="2.2" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="18" cy="12" r="2.2" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8.2 6.6C12 8 12 12 15.8 12M8.2 17.4C12 16 12 12 15.8 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
    icon!(SETTINGS, "cpamc-settings", r#"<circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 2.8v2.4M12 18.8v2.4M2.8 12h2.4M18.8 12h2.4M5.5 5.5l1.7 1.7M16.8 16.8l1.7 1.7M5.5 18.5l1.7-1.7M16.8 7.2l1.7-1.7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
    icon!(SEARCH, "cpamc-search", r#"<circle cx="11" cy="11" r="6.5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M16 16l4.5 4.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
    icon!(PLUS, "cpamc-plus", r#"<path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
    icon!(COLLAPSE, "cpamc-collapse", r#"<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M9 4v16M15.5 10l-2 2 2 2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(EXPAND, "cpamc-expand", r#"<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M9 4v16M13.5 10l2 2-2 2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(CLOSE, "cpamc-close", r#"<path d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
    icon!(DOWNLOAD, "cpamc-download", r#"<path d="M12 4v11M7.5 10.5L12 15l4.5-4.5M5 20h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(UPLOAD, "cpamc-upload", r#"<path d="M12 15V4M7.5 8.5L12 4l4.5 4.5M5 20h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(REFRESH, "cpamc-refresh", r#"<path d="M20 11a8 8 0 0 0-14.6-4.5M4 13a8 8 0 0 0 14.6 4.5M5 3v4h4M19 21v-4h-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    // The 24×24 monochrome CPAMC gateway mark (`src/assets/brand/cpamc-mark.svg`): the open
    // gateway ring, the prompt chevron and the cursor bar. Stroke width 2, like the source.
    icon!(BRAND_MARK, "cpamc-brand-mark", r#"<path d="M17.19 7.15A7.4 7.4 0 1 0 17.19 16.85" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.9 9l3.3 3-3.3 3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M19.4 10.3v3.4" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(EYE, "cpamc-eye", r#"<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.8" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
    icon!(EYE_OFF, "cpamc-eye-off", r#"<path d="M9.9 5.8A9.6 9.6 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a16 16 0 0 1-2.6 3.4M6.6 6.9C3.9 8.6 2.5 12 2.5 12S6 18.5 12 18.5c1.8 0 3.3-.6 4.6-1.4M9.9 9.9a2.8 2.8 0 0 0 4.2 4.2M3 3l18 18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
    icon!(LOGOUT, "cpamc-logout", r#"<path d="M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4M10 16l-4-4 4-4M6 12h10" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);

    /// The shared stroke attributes, for views that add icons of their own.
    pub fn stroke_attrs() -> &'static str {
        STROKE
    }
}

// ---------------------------------------------------------------------------------------------
// Brand: the Cobalt Matrix gateway tile (`src/assets/brand/cpamc-icon.svg`)
// ---------------------------------------------------------------------------------------------

/// The source artwork's coordinate space (`viewBox="0 0 512 512"`).
const BRAND_VIEW: f32 = 512.0;

/// The app tile, `size` points square: the Cobalt Matrix rounded tile (`#143f8a → #061636 →
/// #030a1a` with a `#2f82e6` core glow and a subtle rim), the `#7cc0ff` open gateway ring with its
/// halo, the `#edf5ff` prompt chevron and the luminous white cursor bar. It draws the same
/// geometry as `src/assets/brand/cpamc-icon.svg`; blur filters are approximated with layered
/// translucent strokes since Rune shapes have no filters. Decorative (a11y-hidden): put the
/// product name in text beside it.
pub fn brand_tile(size: f32) -> El {
    brand_tile_keyed(size, "brand")
}

/// [`brand_tile`] with its element keys (`{prefix}-tile`, `{prefix}-core`, `{prefix}-art`)
/// namespaced, so several tiles can be on screen at once (rail, About popover, login card) without
/// colliding Rune element keys.
pub fn brand_tile_keyed(size: f32, key_prefix: &str) -> El {
    let size = size.max(8.0);
    let k = size / BRAND_VIEW;
    let radius = 116.0 * k;
    let core = rune::el()
        .key(format!("{key_prefix}-core"))
        .absolute(0.0, 0.0)
        .size(size, size)
        .radius(radius)
        .radial_gradient([0.49, 0.5], 0.55 * size, [(0.0, srgba(0x2f82e6, 0.6)), (1.0, srgba(0x2f82e6, 0.0))])
        .a11y_hidden();
    let art = rune::canvas_with(|[w, h], _scale| brand_shape(w.min(h) / BRAND_VIEW))
        .key(format!("{key_prefix}-art"))
        .absolute(0.0, 0.0)
        .size(size, size)
        .a11y_hidden();
    rune::el()
        .key(format!("{key_prefix}-tile"))
        .size(size, size)
        .radius(radius)
        .clip_rounded(radius)
        .fill(srgb(0x061636))
        .linear_gradient(
            std::f32::consts::FRAC_PI_4 * 3.0,
            [(0.0, srgb(0x143f8a)), (0.5, srgb(0x061636)), (1.0, srgb(0x030a1a))],
        )
        .child(core)
        .child(art)
        .a11y_hidden()
}

/// sRGB lerp of two `0xRRGGBB` colours.
fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |shift: u32| {
        let x = ((a >> shift) & 0xff) as f32;
        let y = ((b >> shift) & 0xff) as f32;
        ((x + (y - x) * t).round() as u32) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// A colour from `(offset, 0xRRGGBB, alpha)` gradient stops at `t`.
fn stop_color(stops: &[(f32, u32, f32)], t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.0 {
            let f = if b.0 > a.0 { (t - a.0) / (b.0 - a.0) } else { 0.0 };
            return srgba(mix_rgb(a.1, b.1, f), a.2 + (b.2 - a.2) * f);
        }
    }
    let last = stops[stops.len() - 1];
    srgba(last.1, last.2)
}

fn circle_points(c: [f32; 2], r: f32, n: usize) -> Vec<[f32; 2]> {
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

/// The outline of a rounded rectangle, clockwise from the top edge.
fn rounded_rect_points(x: f32, y: f32, w: f32, h: f32, r: f32, per_corner: usize) -> Vec<[f32; 2]> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let corners = [
        ([x + w - r, y + r], -FRAC_PI_2),
        ([x + w - r, y + h - r], 0.0),
        ([x + r, y + h - r], FRAC_PI_2),
        ([x + r, y + r], PI),
    ];
    let mut pts = Vec::with_capacity(4 * (per_corner + 1));
    for (c, start) in corners {
        for i in 0..=per_corner {
            let a = start + FRAC_PI_2 * i as f32 / per_corner as f32;
            pts.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
        }
    }
    pts
}

/// The tile artwork in points for a tile `k × 512` points square.
fn brand_shape(k: f32) -> Shape {
    let s = |v: f32| v * k;
    let p = |x: f32, y: f32| [x * k, y * k];
    let mut shape = Shape::new();

    // Dot matrix fading in towards the rim; only legible on large tiles.
    if k * BRAND_VIEW >= 96.0 {
        let mut y = 14.0;
        while y < BRAND_VIEW {
            let mut x = 14.0;
            while x < BRAND_VIEW {
                let d = (((x - 256.0) / 512.0).powi(2) + ((y - 256.0) / 512.0).powi(2)).sqrt() / 0.62;
                let a = ((d - 0.55) / 0.45).clamp(0.0, 1.0) * 0.55;
                if a > 0.02 && in_tile(x, y) {
                    shape = shape.fill(circle_points(p(x, y), s(1.7).max(0.5), 8), srgba(0x7cc0ff, a));
                }
                x += 28.0;
            }
            y += 28.0;
        }
    }

    // Rim: a 6-unit inset stroke, white .38 at the top fading to .03, then #7cc0ff .2 below.
    let rim_w = s(6.0).max(1.0);
    let rim_alpha = (s(6.0) / rim_w).min(1.0);
    let inset = s(3.0).max(rim_w * 0.5);
    let side = k * BRAND_VIEW - inset * 2.0;
    let rim = rounded_rect_points(inset, inset, side, side, (s(116.0) - inset).max(0.0), 10);
    let rim_stops = [(0.0, 0xffffff, 0.38 * rim_alpha), (0.5, 0xffffff, 0.03 * rim_alpha), (1.0, 0x7cc0ff, 0.2 * rim_alpha)];
    let total = k * BRAND_VIEW;
    for i in 0..rim.len() {
        let (a, b) = (rim[i], rim[(i + 1) % rim.len()]);
        let t = (a[1] + b[1]) * 0.5 / total;
        shape = shape.line(a, b, rim_w, LineCap::Butt, stop_color(&rim_stops, t));
    }

    // Gateway ring: dark well, halo, then the gradient arc (M360.2 160.2 A146 146 0 1 0 360.2 351.8).
    shape = shape.fill(circle_points(p(250.0, 256.0), s(125.0), 64), srgba(0x030a1a, 0.45));
    let center = [250.0, 256.0];
    let ring_r = 146.0;
    let a0 = (160.2f32 - 256.0).atan2(360.2 - 250.0);
    let sweep = std::f32::consts::TAU + 2.0 * a0; // the long way round, counter-clockwise
    let steps = 72;
    let arc: Vec<[f32; 2]> = (0..=steps)
        .map(|i| {
            let a = a0 - sweep * i as f32 / steps as f32;
            [center[0] + ring_r * a.cos(), center[1] + ring_r * a.sin()]
        })
        .collect();
    let arc_pts: Vec<[f32; 2]> = arc.iter().map(|q| p(q[0], q[1])).collect();
    for (extra, alpha) in [(30.0, 0.07), (20.0, 0.10), (10.0, 0.16)] {
        shape = shape.stroke(arc_pts.clone(), s(42.0 + extra * 2.0), srgba(0x2f82e6, alpha));
    }
    // linearGradient x1=.1 y1=.05 → x2=.85 y2=.95 (objectBoundingBox of the arc's bounds ≈ tile).
    let g0 = [0.1 * 512.0, 0.05 * 512.0];
    let gd = [0.75 * 512.0, 0.9 * 512.0];
    let glen2 = gd[0] * gd[0] + gd[1] * gd[1];
    let ring_stops = [(0.0, 0xedf5ff, 1.0), (0.4, 0x7cc0ff, 1.0), (1.0, 0x2f82e6, 1.0)];
    let chunk = 3;
    let mut i = 0;
    while i < arc.len() - 1 {
        let j = (i + chunk).min(arc.len() - 1);
        let mid = arc[(i + j) / 2];
        let t = ((mid[0] - g0[0]) * gd[0] + (mid[1] - g0[1]) * gd[1]) / glen2;
        shape = shape.stroke(arc_pts[i..=j].to_vec(), s(42.0), stop_color(&ring_stops, t));
        i = j;
    }

    // Prompt chevron (M212 192 l68 64 -68 64).
    shape = shape.stroke(vec![p(212.0, 192.0), p(280.0, 256.0), p(212.0, 320.0)], s(42.0), srgb(0xedf5ff));

    // Cursor bar with its spark glow.
    for (grow, alpha) in [(26.0, 0.10), (17.0, 0.16), (9.0, 0.26)] {
        shape = shape.rounded_rect(
            [s(377.0 - grow), s(212.0 - grow), s(38.0 + grow * 2.0), s(88.0 + grow * 2.0)],
            s(13.0 + grow),
            srgba(0x7cc0ff, alpha),
        );
    }
    shape.rounded_rect([s(377.0), s(212.0), s(38.0), s(88.0)], s(13.0), srgb(0xffffff))
}

/// Whether a point (source units) lies inside the 512 tile's rounded corners.
fn in_tile(x: f32, y: f32) -> bool {
    let r = 116.0;
    let cx = x.clamp(r, BRAND_VIEW - r);
    let cy = y.clamp(r, BRAND_VIEW - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

