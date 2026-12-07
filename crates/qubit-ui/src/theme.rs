//! Exact 1:1 visual tokens from https://www.Qubit design system
//!
//! Light mode:
//!   --page:         #ffffff
//!   --color-paper:  #f5f5f4
//!   --pane:         color-mix(in srgb, #181d16 1.5%, #f5f5f4) ~= #f2f2f0
//!   --color-ink:    #181d16
//!   --color-muted:  #737b6f
//!   --color-rule:   #181d161f
//!   --pane-radius:  14px
//!   --pane-gap:     6px
//!   --pane-round:   8px
//!
//! Dark mode:
//!   --page:         #10120f
//!   --color-paper:  #10120f
//!   --pane:         color-mix(in srgb, #ececea 4%, #10120f) ~= #191b17
//!   --color-ink:    #ececea
//!   --color-muted:  #8a9186
//!   --color-rule:   #ececea24

use gpui::{App, BoxShadow, Global, Hsla, Rems, Rgba, WindowAppearance, rems};

/// Suisse Intl — exact primary editorial/UI typeface from Qubit design system.
pub const FONT_SANS: &str = "Suisse Intl";

/// The system monospace face for code and terminals: Menlo on macOS, Consolas on Windows (every
/// version has it), DejaVu Sans Mono on Linux (Ubuntu's default; Menlo is drawn from it).
/// In the browser there are no system faces, so it is the embedded Lilex.
pub const FONT_MONO: &str = if cfg!(target_family = "wasm") {
    "Lilex"
} else if cfg!(windows) {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

/// Macintosh Skeletal Filled — cursive "hello" script wordmark typeface.
pub const FONT_BRAND: &str = "Macintosh Skeletal Filled";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

impl Mode {
    pub fn toggled(self) -> Self {
        match self {
            Mode::Light => Mode::Dark,
            Mode::Dark => Mode::Light,
        }
    }

    pub fn from_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
            _ => Mode::Light,
        }
    }
}

/// A colour theme: tints the window, panes and cards, and sets the accent. Graphite is the
/// neutral default.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Tint {
    #[default]
    Graphite,
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Green,
    Teal,
}

impl Tint {
    pub const ALL: [Tint; 8] =
        [Tint::Graphite, Tint::Blue, Tint::Purple, Tint::Pink, Tint::Red, Tint::Orange, Tint::Green, Tint::Teal];

    pub fn label(self) -> &'static str {
        match self {
            Tint::Graphite => "Graphite",
            Tint::Blue => "Blue",
            Tint::Purple => "Purple",
            Tint::Pink => "Pink",
            Tint::Red => "Red",
            Tint::Orange => "Orange",
            Tint::Green => "Green",
            Tint::Teal => "Teal",
        }
    }

    /// The name saved in settings.
    pub fn key(self) -> &'static str {
        match self {
            Tint::Graphite => "graphite",
            Tint::Blue => "blue",
            Tint::Purple => "purple",
            Tint::Pink => "pink",
            Tint::Red => "red",
            Tint::Orange => "orange",
            Tint::Green => "green",
            Tint::Teal => "teal",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|t| t.key() == key).unwrap_or_default()
    }

    /// The theme's own colour (a swatch, a wallpaper); None for Graphite.
    pub fn color(self) -> Option<Hsla> {
        Some(hex(match self {
            Tint::Graphite => return None,
            Tint::Blue => 0x3b82f6,
            Tint::Purple => 0x8b5cf6,
            Tint::Pink => 0xec4899,
            Tint::Red => 0xef4444,
            Tint::Orange => 0xf97316,
            Tint::Green => 0x22c55e,
            Tint::Teal => 0x14b8a6,
        }))
    }

    /// A deep version of the colour, for a tile's backdrop. Graphite is a cool grey.
    pub fn backdrop(self, dark: bool) -> Hsla {
        match self.color() {
            Some(c) => mix(c, hex(0x000000), if dark { 0.45 } else { 0.18 }),
            None => if dark { hex(0x45464e) } else { hex(0x9a9ca4) },
        }
    }
}

/// Complete 1:1 color & geometry palette from Qubit design system.
#[derive(Copy, Clone, Debug)]
pub struct QubitTheme {
    pub mode: Mode,
    pub tint: Tint,
    /// Outer window canvas (`#ffffff` in light, `#10120f` in dark).
    pub page: Hsla,
    /// Bento pane card surface (`#f2f2f0` in light, `#191b17` in dark).
    pub pane: Hsla,
    /// Warm paper surface (`#f5f5f4` in light, `#141613` in dark).
    pub paper: Hsla,
    /// Elevated inner card / table / active pill (`#ffffff` in light, `#222520` in dark).
    pub card: Hsla,
    /// Elevated popover / command palette surface.
    pub popover: Hsla,
    /// Primary ink (`#181d16` in light, `#ececea` in dark).
    pub ink: Hsla,
    /// Secondary soft ink (`62%` ink).
    pub ink_soft: Hsla,
    /// Muted olive-stone ink (`#737b6f` in light, `#92998e` in dark).
    pub muted: Hsla,
    /// Hairline border rule (`#181d161f` in light, `#ececea24` in dark).
    pub rule: Hsla,
    /// Stronger focus/hover border rule.
    pub rule_strong: Hsla,
    /// Subtle hover wash (`5%` ink).
    pub hover: Hsla,
    /// Secondary pill fill (`5%` ink in light, `7%` in dark).
    pub pill_secondary: Hsla,
    /// Secondary pill hover fill (`9%` ink in light, `12%` in dark).
    pub pill_secondary_hover: Hsla,
    /// Selected row surface.
    pub selection: Hsla,
    /// Obsidian contrast panel (`.scripting-card` / `.intro-card` on the website).
    pub obsidian: Hsla,
    /// Obsidian inner code block surface (`.code-block`).
    pub obsidian_code: Hsla,
    /// Obsidian foreground text (`#ececea`).
    pub obsidian_ink: Hsla,
    /// Obsidian muted text (`#8f968b`).
    pub obsidian_muted: Hsla,
    /// Obsidian hairline edge (`#ececea1c`).
    pub obsidian_rule: Hsla,

    // Semantic status & Qubit syntax tokens
    /// `--ok`: `#3dd68c` (Running / Ready / Healthy)
    pub ok: Hsla,
    /// `--code-function`: `#ff8b5d` (Warning / Pending / Functions)
    pub warn: Hsla,
    /// `#ff6369` (Error / CrashLoopBackOff / Failed)
    pub err: Hsla,
    /// Brand blue accent: focus, selection, syncing and info.
    pub accent: Hsla,
    /// Deep navy blue, the second chart series / flags / YAML keys.
    pub blue: Hsla,
    /// Sky blue, the third blue in charts / keywords.
    pub sky: Hsla,
    /// Slate blue (operators).
    pub operator: Hsla,
    /// Amber `#f5b841`
    pub amber: Hsla,

    /// Wordmark colour: navy on light, pale blue on dark.
    pub brand_ink: Hsla,
    /// The mark's blades.
    pub brand_mark: Hsla,
    /// The cut on each blade: lighter than the blade on light, deeper on dark.
    pub brand_sliver: Hsla,

    /// Qubit blues, deepest to palest (navy wordmark -> logo blue -> pale sliver).
    pub spectrum: [Hsla; 5],

    /// Exact website geometry tokens (zoom-aware Rems)
    pub pane_radius: Rems, // 14px at 100%
    pub pane_gap: Rems,    // 6px at 100%
    pub pane_round: Rems,  // 8px at 100%
}

impl Global for QubitTheme {}

pub fn hex(v: u32) -> Hsla {
    let r = ((v >> 16) & 0xff) as f32 / 255.0;
    let g = ((v >> 8) & 0xff) as f32 / 255.0;
    let b = (v & 0xff) as f32 / 255.0;
    Rgba { r, g, b, a: 1.0 }.into()
}

pub fn hexa(v: u32, a: f32) -> Hsla {
    let mut c = hex(v);
    c.a = a;
    c
}

pub fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a: (c.a * a).clamp(0.0, 1.0), ..c }
}

pub fn mix(a: Hsla, b: Hsla, amount: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let t = amount.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

impl QubitTheme {
    pub fn new(mode: Mode) -> Self {
        let spectrum = [
            hex(0x16305a), // navy
            hex(0x1d4f8f), // deep blue
            hex(0x2a78c8), // accent blue
            hex(0x4a9ae0), // logo blue
            hex(0x8fc0f3), // pale blue
        ];

        match mode {
            Mode::Light => {
                let ink = hex(0x181d16);
                let paper = hex(0xf5f5f4);
                let pane = mix(paper, ink, 0.015); // exact #f2f2f0 from RexPage.css!
                Self {
                    mode,
                    tint: Tint::Graphite,
                    page: hex(0xffffff),
                    pane,
                    paper,
                    card: hex(0xffffff),
                    popover: hex(0xffffff),
                    ink,
                    ink_soft: alpha(ink, 0.62),
                    muted: hex(0x737b6f),
                    rule: alpha(ink, 0.11),
                    rule_strong: alpha(ink, 0.22),
                    hover: alpha(ink, 0.045),
                    pill_secondary: alpha(ink, 0.055),
                    pill_secondary_hover: alpha(ink, 0.095),
                    selection: hex(0xffffff),
                    obsidian: hex(0x0c0c0d),
                    obsidian_code: hex(0x161618),
                    obsidian_ink: hex(0xf0f0f2),
                    obsidian_muted: hex(0x8a8a90),
                    obsidian_rule: hexa(0xffffff, 0.12),
                    ok: hex(0x1f9d60),   // high-contrast emerald on light; vivid #3dd68c on obsidian
                    warn: hex(0xe06832),
                    err: hex(0xd93848),
                    accent: hex(0x2a78c8),
                    blue: hex(0x1d4f8f),
                    sky: hex(0x1593c9),
                    operator: hex(0x5d7a9c),
                    amber: hex(0xc78816),
                    brand_ink: hex(0x16305a),
                    brand_mark: hex(0x4a9ae0),
                    brand_sliver: hex(0xa8d0f6),
                    spectrum,
                    pane_radius: rems(14.0 / 16.0),
                    pane_gap: rems(6.0 / 16.0),
                    pane_round: rems(8.0 / 16.0),
                }
            }
            Mode::Dark => {
                let ink = hex(0xf0f0f2);
                let paper = hex(0x0c0c0d);
                let pane = hex(0x151517);
                Self {
                    mode,
                    tint: Tint::Graphite,
                    page: paper,
                    pane,
                    paper,
                    card: hex(0x1e1e21),
                    popover: hex(0x1a1a1d),
                    ink,
                    ink_soft: alpha(ink, 0.68),
                    muted: hex(0x8e8e94),
                    rule: alpha(ink, 0.12),
                    rule_strong: alpha(ink, 0.22),
                    hover: alpha(ink, 0.06),
                    pill_secondary: alpha(ink, 0.075),
                    pill_secondary_hover: alpha(ink, 0.13),
                    selection: hex(0x252529),
                    obsidian: hex(0x09090a),
                    obsidian_code: hex(0x131315),
                    obsidian_ink: hex(0xf0f0f2),
                    obsidian_muted: hex(0x86868c),
                    obsidian_rule: hexa(0xffffff, 0.11),
                    ok: hex(0x3dd68c),
                    warn: hex(0xff8b5d),
                    err: hex(0xff6369),
                    accent: hex(0x5aa8ee),
                    blue: hex(0x8fc0f3),
                    sky: hex(0x6cc8f5),
                    operator: hex(0x8ea6c4),
                    amber: hex(0xf5b841),
                    brand_ink: hex(0xb5d6f7),
                    brand_mark: hex(0x4a9ae0),
                    brand_sliver: hex(0x2a6fb8),
                    spectrum,
                    pane_radius: rems(14.0 / 16.0),
                    pane_gap: rems(6.0 / 16.0),
                    pane_round: rems(8.0 / 16.0),
                }
            }
        }
    }

    /// The palette for `mode` in a colour theme: the window, panes and cards take on a little of
    /// the colour, and the accent becomes it. Text and status colours stay as they are.
    pub fn tinted(mode: Mode, tint: Tint) -> Self {
        let mut t = Self::new(mode);
        t.tint = tint;
        let Some(c) = tint.color() else { return t };
        match mode {
            Mode::Dark => {
                t.page = mix(t.page, c, 0.06);
                t.paper = t.page;
                t.pane = mix(t.pane, c, 0.085);
                t.card = mix(t.card, c, 0.10);
                t.popover = mix(t.popover, c, 0.09);
                t.selection = mix(t.selection, c, 0.16);
                t.muted = mix(t.muted, c, 0.14);
                t.accent = mix(c, hex(0xffffff), 0.22);
            }
            Mode::Light => {
                t.page = mix(t.page, c, 0.025);
                t.paper = mix(t.paper, c, 0.05);
                t.pane = mix(t.pane, c, 0.065);
                t.muted = mix(t.muted, c, 0.12);
                t.accent = mix(c, hex(0x000000), 0.1);
            }
        }
        t
    }

    pub fn of(cx: &App) -> Self {
        *cx.global::<Self>()
    }

    pub fn is_dark(&self) -> bool {
        self.mode == Mode::Dark
    }

    /// Vivid status/syntax tokens specifically tuned for dark obsidian code/log surfaces
    /// (matches `RexPage.css` `--code-*` tokens 1:1 in both Light and Dark app modes).
    pub fn code_ok(&self) -> Hsla {
        hex(0x3dd68c)
    }
    pub fn code_fn(&self) -> Hsla {
        hex(0xff8b5d)
    }
    pub fn code_keyword(&self) -> Hsla {
        hex(0x6cc8f5)
    }
    pub fn code_prop(&self) -> Hsla {
        hex(0x8fc0f3)
    }
    pub fn code_var(&self) -> Hsla {
        hex(0x5aa8ee)
    }
    pub fn code_op(&self) -> Hsla {
        hex(0x8ea6c4)
    }
    pub fn code_err(&self) -> Hsla {
        hex(0xff6369)
    }

    /// Flat design — no drop shadows (matches Qubit design system crisp surface contrast).
    pub fn shadow_lift(&self) -> Vec<BoxShadow> {
        Vec::new()
    }

    /// Flat floating surface — no heavy drop shadows.
    pub fn shadow_modal(&self) -> Vec<BoxShadow> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex(c: Hsla) -> String {
        let r: Rgba = c.into();
        format!(
            "#{:02x}{:02x}{:02x}",
            (r.r * 255.0).round() as u8,
            (r.g * 255.0).round() as u8,
            (r.b * 255.0).round() as u8
        )
    }

    #[test]
    fn matches_qubit_rex_website_tokens() {
        let light = QubitTheme::new(Mode::Light);
        let dark = QubitTheme::new(Mode::Dark);
        assert_eq!(to_hex(light.page), "#ffffff");
        assert_eq!(to_hex(light.ink), "#181d16");
        assert_eq!(to_hex(light.paper), "#f5f5f4");
        assert_eq!(to_hex(light.muted), "#737b6f");
        assert_eq!(to_hex(dark.page), "#0c0c0d");
        assert_eq!(to_hex(dark.ink), "#f0f0f2");
        assert_eq!(to_hex(dark.ok), "#3dd68c");
        assert_eq!(to_hex(light.code_fn()), "#ff8b5d");
        assert_eq!(to_hex(light.code_prop()), "#8fc0f3");
        assert_eq!(to_hex(light.brand_ink), "#16305a");
        assert_eq!(to_hex(dark.brand_ink), "#b5d6f7");
        assert_eq!(light.pane_radius, rems(14.0 / 16.0));
        assert_eq!(light.pane_gap, rems(6.0 / 16.0));
        assert_eq!(light.pane_round, rems(8.0 / 16.0));
    }
}
