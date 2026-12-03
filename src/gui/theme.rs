//! Rustloader design-system theme — dark, rust/copper accent.
//!
//! Every color, radius, and font here maps 1:1 to a token in
//! `design-system/tokens/*.css` (the CSS custom-property name is noted next to
//! each constant). Web-only effects (backdrop blur, gradient hairlines,
//! custom easing) degrade to the solid fallbacks documented in
//! `design-system/readme.md`: glass panels become solid `--bg-2` cards, the
//! gradient hairline becomes a 1px `rgba(244,241,236,0.05)` line, and motion
//! stays on Iced defaults.

use iced::widget::{
    button, checkbox, container, overlay::menu, pick_list, radio, scrollable, slider, text_input,
    toggler,
};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector};
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

/// Build a [`Color`] from 8-bit channels in a `const` context
/// (`Color::from_rgb8` is not `const` in iced 0.12).
const fn rgb8(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

/// Like [`rgb8`] with an alpha channel.
const fn rgba8(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a)
}

/// One set of colours from `tokens/colors.css` and `tokens/effects.css`:
/// [`Palette::DARK`] is `:root`, [`Palette::LIGHT`] the `[data-theme="light"]`
/// adaptation. Views read the active one through the functions below, so a
/// switch shows on the next frame.
pub struct Palette {
    pub name: &'static str,
    // Surfaces
    pub bg_0: Color,           // --bg-0, window base
    pub bg_1: Color,           // --bg-1, raised panel
    pub bg_2: Color,           // --bg-2, card (glass fallback)
    pub bg_3: Color,           // --bg-3, hover / nested
    pub bg_input: Color,       // --bg-input
    pub bg_accent_soft: Color, // --bg-accent-soft
    pub bg_danger_soft: Color, // --bg-danger-soft
    // Text
    pub fg_1: Color,         // --fg-1, primary
    pub fg_2: Color,         // --fg-2, secondary
    pub fg_3: Color,         // --fg-3, tertiary / labels
    pub fg_disabled: Color,  // --fg-disabled
    pub fg_on_accent: Color, // --fg-on-accent
    // Accent and data
    pub accent: Color,         // --accent
    pub accent_hover: Color,   // --accent-hover
    pub accent_pressed: Color, // --accent-pressed
    /// Reserved for live data (speeds, hot numerals), never for chrome.
    pub data_hot: Color, // --data-hot
    // Status
    pub success: Color,    // --success-500
    pub warning: Color,    // --warning-500
    pub danger: Color,     // --danger-500
    pub danger_400: Color, // --danger-400
    // Borders and hairlines
    pub border_hairline: Color, // --border-hairline
    pub border_strong: Color,   // --border-strong
    pub border_accent: Color,   // --border-accent
    pub progress_track: Color,  // --progress-track
    pub scroller_hover: Color,
    pub shadow_accent: Shadow, // --shadow-accent
}

impl Palette {
    pub const DARK: Palette = Palette {
        name: "Rustloader Dark",
        bg_0: rgb8(0x0A, 0x09, 0x08),
        bg_1: rgb8(0x12, 0x11, 0x10),
        bg_2: rgb8(0x1A, 0x18, 0x15),
        bg_3: rgb8(0x23, 0x20, 0x1B),
        bg_input: rgb8(0x14, 0x12, 0x0F),
        bg_accent_soft: rgba8(0xCF, 0x6F, 0x38, 0.12),
        bg_danger_soft: rgba8(0xD9, 0x50, 0x3B, 0.12),
        fg_1: rgb8(0xF4, 0xF1, 0xEC),
        fg_2: rgb8(0xB7, 0xB0, 0xA6),
        fg_3: rgb8(0x7E, 0x78, 0x6E),
        fg_disabled: rgb8(0x55, 0x50, 0x4A),
        fg_on_accent: rgb8(0x15, 0x0C, 0x06),
        accent: rgb8(0xCF, 0x6F, 0x38),         // --rust-500
        accent_hover: rgb8(0xDE, 0x8B, 0x54),   // --rust-400
        accent_pressed: rgb8(0xA9, 0x57, 0x2B), // --rust-600
        data_hot: rgb8(0xE9, 0xB4, 0x4C),       // --amber-400
        success: rgb8(0x3A, 0xAE, 0x6F),
        warning: rgb8(0xD9, 0x9A, 0x2B),
        danger: rgb8(0xD9, 0x50, 0x3B),
        danger_400: rgb8(0xEA, 0x6E, 0x5A),
        border_hairline: rgba8(0xF4, 0xF1, 0xEC, 0.08),
        border_strong: rgba8(0xF4, 0xF1, 0xEC, 0.14),
        border_accent: rgba8(0xCF, 0x6F, 0x38, 0.45),
        progress_track: rgba8(0xF4, 0xF1, 0xEC, 0.07),
        scroller_hover: rgba8(0xF4, 0xF1, 0xEC, 0.25),
        shadow_accent: Shadow {
            color: rgba8(0xCF, 0x6F, 0x38, 0.25),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        },
    };

    pub const LIGHT: Palette = Palette {
        name: "Rustloader Light",
        bg_0: rgb8(0xF6, 0xF3, 0xEE), // warm paper
        bg_1: rgb8(0xFF, 0xFF, 0xFF),
        bg_2: rgb8(0xFF, 0xFF, 0xFF),
        bg_3: rgb8(0xF0, 0xEB, 0xE3),
        bg_input: rgb8(0xFF, 0xFF, 0xFF),
        bg_accent_soft: rgba8(0xCF, 0x6F, 0x38, 0.10),
        bg_danger_soft: rgba8(0xD9, 0x50, 0x3B, 0.10),
        fg_1: rgb8(0x22, 0x1E, 0x19),
        fg_2: rgb8(0x5C, 0x56, 0x4D),
        fg_3: rgb8(0x8A, 0x83, 0x78),
        fg_disabled: rgb8(0xB5, 0xAE, 0xA3),
        fg_on_accent: rgb8(0xFF, 0xF6, 0xEE),
        accent: rgb8(0xA9, 0x57, 0x2B),         // --rust-600
        accent_hover: rgb8(0xCF, 0x6F, 0x38),   // --rust-500
        accent_pressed: rgb8(0x7F, 0x42, 0x22), // --rust-700
        // The token says --amber-500, 2.4:1 on white; its light --warning-400
        // keeps the amber at 3.3:1.
        data_hot: rgb8(0xB5, 0x7F, 0x1B),
        // Status colours are drawn as text: the light --success-400 and
        // --warning-400 (the -500s are under 3:1 on white).
        success: rgb8(0x2E, 0x9A, 0x60),
        warning: rgb8(0xB5, 0x7F, 0x1B),
        danger: rgb8(0xD9, 0x50, 0x3B),
        danger_400: rgb8(0xC9, 0x43, 0x2F),
        border_hairline: rgba8(0x22, 0x1E, 0x19, 0.10),
        border_strong: rgba8(0x22, 0x1E, 0x19, 0.16),
        border_accent: rgba8(0xA9, 0x57, 0x2B, 0.5),
        progress_track: rgba8(0x22, 0x1E, 0x19, 0.08),
        scroller_hover: rgba8(0x22, 0x1E, 0x19, 0.25),
        shadow_accent: Shadow {
            color: rgba8(0xA9, 0x57, 0x2B, 0.22),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        },
    };
}

static LIGHT: AtomicBool = AtomicBool::new(false);

/// Choose the light or the dark palette for everything drawn from now on.
pub fn set_light(light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
}

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

pub fn palette() -> &'static Palette {
    if is_light() {
        &Palette::LIGHT
    } else {
        &Palette::DARK
    }
}

pub fn fg_1() -> Color {
    palette().fg_1
}
pub fn fg_2() -> Color {
    palette().fg_2
}
pub fn fg_3() -> Color {
    palette().fg_3
}
pub fn accent() -> Color {
    palette().accent
}
/// Live data only (speeds, hot numerals).
pub fn data_hot() -> Color {
    palette().data_hot
}
pub fn success() -> Color {
    palette().success
}
pub fn warning() -> Color {
    palette().warning
}
pub fn danger() -> Color {
    palette().danger
}
pub fn danger_400() -> Color {
    palette().danger_400
}
pub fn fg_on_accent() -> Color {
    palette().fg_on_accent
}
pub fn bg_accent_soft() -> Color {
    palette().bg_accent_soft
}

/// A rounded label behind a count or a short status word.
pub struct Pill(pub Color);

impl container::StyleSheet for Pill {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            background: Some(Background::Color(self.0)),
            border: Border {
                radius: 999.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

// --- Radius scale (tokens/spacing.css): precise, not bubbly ---

pub const RADIUS_BAR: f32 = 4.0; // --radius-xs, progress bars / tags
pub const RADIUS_CONTROL: f32 = 8.0; // --radius-md, buttons / inputs
pub const RADIUS_CARD: f32 = 10.0; // --radius-lg, cards

// --- Fonts (tokens/typography.css): Geist for UI, Geist Mono for data ---

pub const FONT_UI: Font = Font::with_name("Geist");
pub const FONT_UI_SEMIBOLD: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::with_name("Geist")
};
/// Every speed, size, ETA, %, path, and timestamp renders in Geist Mono.
pub const FONT_MONO: Font = Font::with_name("Geist Mono");

/// Shaping for content-derived text: video titles, filenames/paths, error
/// messages, and URLs — anything whose characters we don't control.
///
/// Geist and Geist Mono are Latin-only. Iced's default `Shaping::Basic` maps
/// every character through the requested font's charmap alone, so Arabic,
/// CJK, and emoji render as tofu (□). `Shaping::Advanced` enables
/// cosmic-text's per-script fallback to the system fonts already loaded in
/// the font database, keeping Geist first for the glyphs it has. Latin-only
/// UI chrome (buttons, labels) stays on the cheaper `Basic` default.
pub const SHAPING_CONTENT: iced::widget::text::Shaping = iced::widget::text::Shaping::Advanced;

/// The bundled Geist / Geist Mono binaries (OFL-1.1, `assets/fonts/OFL.txt`),
/// registered with Iced via `Settings::fonts`. Weights follow
/// `tokens/fonts.css`: Geist 400/500/600/700, Geist Mono 400/500/600.
pub fn font_bytes() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../../assets/fonts/Geist-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Geist-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Geist-SemiBold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Geist-Bold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/GeistMono-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/GeistMono-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/GeistMono-SemiBold.ttf").as_slice()),
    ]
}

/// The application theme: Iced's palette mapped to the design tokens, so
/// built-in widgets (pick_list, slider, toggler, tooltip) derive styles
/// consistent with the custom ones below, in the active palette.
pub fn app_theme() -> Theme {
    let p = palette();
    Theme::custom(
        p.name.to_string(),
        iced::theme::Palette {
            background: p.bg_0,
            text: p.fg_1,
            primary: p.accent,
            success: p.success,
            danger: p.danger,
        },
    )
}

const NO_SHADOW: Shadow = Shadow {
    color: Color::TRANSPARENT,
    offset: Vector::new(0.0, 0.0),
    blur_radius: 0.0,
};

// --- Container Styles ---

/// The window background: flat `--bg-0` near-black. The design system bans
/// image backgrounds and big gradients; depth comes from elevation steps.
pub struct WindowContainer;

impl container::StyleSheet for WindowContainer {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            text_color: Some(palette().fg_1),
            background: Some(Background::Color(palette().bg_0)),
            ..Default::default()
        }
    }
}

/// Card surface: solid `--bg-2` (the documented Iced fallback for the
/// web-only glass), 1px hairline, `--radius-lg`.
pub struct GlassContainer;

impl container::StyleSheet for GlassContainer {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            text_color: Some(palette().fg_1),
            background: Some(Background::Color(palette().bg_2)),
            border: Border {
                color: palette().border_hairline,
                width: 1.0,
                radius: RADIUS_CARD.into(),
            },
            // No --shadow-1: tiny-skia 0.12.1 draws quad shadows without
            // the clip mask, so a scrolled card's shadow leaked past its scroll
            // area (a grey band in Light). The hairline marks the edge.
            shadow: NO_SHADOW,
        }
    }
}

/// Sidebar: raised `--bg-1` panel with a hairline edge.
pub struct SidebarContainer;

impl container::StyleSheet for SidebarContainer {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            text_color: Some(palette().fg_2),
            background: Some(Background::Color(palette().bg_1)),
            border: Border {
                color: palette().border_hairline,
                width: 1.0,
                radius: 0.0.into(),
            },
            shadow: NO_SHADOW,
        }
    }
}

// --- Button Styles ---

/// Primary CTA: solid rust fill; hover brightens to `--accent-hover` with the
/// accent glow, press darkens to `--accent-pressed` (no scale-shrink).
pub struct PrimaryButton;

impl button::StyleSheet for PrimaryButton {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: Some(Background::Color(palette().accent)),
            text_color: palette().fg_on_accent,
            border: Border {
                radius: RADIUS_CONTROL.into(),
                ..Default::default()
            },
            shadow: NO_SHADOW,
            shadow_offset: Vector::new(0.0, 0.0),
        }
    }

    fn hovered(&self, style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: Some(Background::Color(palette().accent_hover)),
            shadow: palette().shadow_accent,
            ..self.active(style)
        }
    }

    fn pressed(&self, style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: Some(Background::Color(palette().accent_pressed)),
            ..self.active(style)
        }
    }
}

/// Secondary: card surface with a strong border; hover steps up one
/// elevation (`--surface-hover`).
pub struct SecondaryButton;

impl button::StyleSheet for SecondaryButton {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: Some(Background::Color(palette().bg_2)),
            text_color: palette().fg_1,
            border: Border {
                radius: RADIUS_CONTROL.into(),
                color: palette().border_strong,
                width: 1.0,
            },
            shadow: NO_SHADOW,
            shadow_offset: Vector::new(0.0, 0.0),
        }
    }

    fn hovered(&self, style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: Some(Background::Color(palette().bg_3)),
            ..self.active(style)
        }
    }
}

/// Sidebar navigation entries: active gets the soft accent wash.
pub enum SidebarButtonStyle {
    Active,
    Inactive,
}

impl button::StyleSheet for SidebarButtonStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> button::Appearance {
        match self {
            Self::Active => button::Appearance {
                background: Some(Background::Color(palette().bg_accent_soft)),
                text_color: palette().fg_1,
                border: Border {
                    radius: RADIUS_CONTROL.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            Self::Inactive => button::Appearance {
                background: None,
                text_color: palette().fg_2,
                border: Border {
                    radius: RADIUS_CONTROL.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }

    fn hovered(&self, style: &Self::Style) -> button::Appearance {
        match self {
            Self::Active => self.active(style),
            Self::Inactive => button::Appearance {
                text_color: palette().fg_1,
                background: Some(Background::Color(palette().bg_3)),
                border: Border {
                    radius: RADIUS_CONTROL.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }
}

/// Ghost button: transparent at rest; hover steps up one elevation and
/// brightens the text one step.
pub struct IconButton;

impl button::StyleSheet for IconButton {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: None,
            text_color: palette().fg_2,
            border: Border {
                radius: RADIUS_CONTROL.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn hovered(&self, _style: &Self::Style) -> button::Appearance {
        button::Appearance {
            text_color: palette().fg_1,
            background: Some(Background::Color(palette().bg_3)),
            border: Border {
                radius: RADIUS_CONTROL.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Destructive ghost: danger text, soft danger wash on hover.
pub struct DestructiveButton;

impl button::StyleSheet for DestructiveButton {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: None,
            text_color: palette().danger_400,
            border: Border {
                radius: RADIUS_CONTROL.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn hovered(&self, _style: &Self::Style) -> button::Appearance {
        button::Appearance {
            background: Some(Background::Color(palette().bg_danger_soft)),
            text_color: palette().danger_400,
            border: Border {
                radius: RADIUS_CONTROL.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

// --- Input Styles ---

pub struct InputStyle;

impl text_input::StyleSheet for InputStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> text_input::Appearance {
        text_input::Appearance {
            background: Background::Color(palette().bg_input),
            border: Border {
                radius: RADIUS_CONTROL.into(),
                width: 1.0,
                color: palette().border_strong,
            },
            icon_color: palette().fg_3,
        }
    }

    fn focused(&self, style: &Self::Style) -> text_input::Appearance {
        let active = self.active(style);
        text_input::Appearance {
            border: Border {
                color: palette().border_accent,
                ..active.border
            },
            ..active
        }
    }

    fn placeholder_color(&self, _style: &Self::Style) -> Color {
        palette().fg_3
    }

    fn value_color(&self, _style: &Self::Style) -> Color {
        palette().fg_1
    }

    fn selection_color(&self, _style: &Self::Style) -> Color {
        Color {
            a: 0.35,
            ..palette().accent
        }
    }

    fn disabled(&self, style: &Self::Style) -> text_input::Appearance {
        let active = self.active(style);
        text_input::Appearance {
            background: Background::Color(palette().bg_1),
            ..active
        }
    }

    fn disabled_color(&self, _style: &Self::Style) -> Color {
        palette().fg_disabled
    }
}

pub struct InputErrorStyle;

impl text_input::StyleSheet for InputErrorStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> text_input::Appearance {
        text_input::Appearance {
            background: Background::Color(palette().bg_input),
            border: Border {
                radius: RADIUS_CONTROL.into(),
                width: 1.0,
                color: palette().danger_400,
            },
            icon_color: palette().danger_400,
        }
    }

    fn focused(&self, style: &Self::Style) -> text_input::Appearance {
        self.active(style)
    }

    fn placeholder_color(&self, _style: &Self::Style) -> Color {
        palette().fg_3
    }

    fn value_color(&self, _style: &Self::Style) -> Color {
        palette().fg_1
    }

    fn selection_color(&self, _style: &Self::Style) -> Color {
        Color {
            a: 0.3,
            ..palette().danger
        }
    }

    fn disabled(&self, style: &Self::Style) -> text_input::Appearance {
        let active = self.active(style);
        text_input::Appearance {
            background: Background::Color(palette().bg_1),
            ..active
        }
    }

    fn disabled_color(&self, _style: &Self::Style) -> Color {
        palette().fg_disabled
    }
}

// --- Scrollable Styles ---

pub struct ScrollableStyle;

impl scrollable::StyleSheet for ScrollableStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> scrollable::Appearance {
        scrollable::Appearance {
            container: container::Appearance::default(),
            scrollbar: scrollable::Scrollbar {
                background: Some(Background::Color(Color::TRANSPARENT)),
                border: Border::default(),
                scroller: scrollable::Scroller {
                    color: palette().border_strong,
                    border: Border {
                        radius: RADIUS_BAR.into(),
                        ..Default::default()
                    },
                },
            },
            gap: None,
        }
    }

    fn hovered(
        &self,
        style: &Self::Style,
        is_mouse_over_scrollbar: bool,
    ) -> scrollable::Appearance {
        let active = self.active(style);
        if is_mouse_over_scrollbar {
            scrollable::Appearance {
                scrollbar: scrollable::Scrollbar {
                    scroller: scrollable::Scroller {
                        color: palette().scroller_hover,
                        ..active.scrollbar.scroller
                    },
                    ..active.scrollbar
                },
                ..active
            }
        } else {
            active
        }
    }
}

// --- Progress Bar Styles ---
//
// Bar states per the design system: active = rust, completed = green,
// paused = dimmed amber, stalled = amber (the web pulse animation degrades
// to a solid fill in Iced). All bars sit on `--progress-track` with
// `--radius-xs` corners.

pub struct ProgressBarStyle;

impl iced::widget::progress_bar::StyleSheet for ProgressBarStyle {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> iced::widget::progress_bar::Appearance {
        iced::widget::progress_bar::Appearance {
            background: Background::Color(palette().progress_track),
            bar: Background::Color(palette().accent),
            border_radius: RADIUS_BAR.into(),
        }
    }
}

pub struct ProgressBarCompleted;

impl iced::widget::progress_bar::StyleSheet for ProgressBarCompleted {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> iced::widget::progress_bar::Appearance {
        iced::widget::progress_bar::Appearance {
            background: Background::Color(palette().progress_track),
            bar: Background::Color(palette().success),
            border_radius: RADIUS_BAR.into(),
        }
    }
}

pub struct ProgressBarDimmed;

impl iced::widget::progress_bar::StyleSheet for ProgressBarDimmed {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> iced::widget::progress_bar::Appearance {
        iced::widget::progress_bar::Appearance {
            background: Background::Color(palette().progress_track),
            bar: Background::Color(Color {
                a: 0.5,
                ..palette().data_hot
            }),
            border_radius: RADIUS_BAR.into(),
        }
    }
}

/// v0.6.0: Style for stalled downloads (amber/warning)
pub struct ProgressBarStalled;

impl iced::widget::progress_bar::StyleSheet for ProgressBarStalled {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> iced::widget::progress_bar::Appearance {
        iced::widget::progress_bar::Appearance {
            background: Background::Color(palette().progress_track),
            bar: Background::Color(palette().data_hot),
            border_radius: RADIUS_BAR.into(),
        }
    }
}

// --- Form controls: one look for pickers, switches, sliders, checks ---

/// Dropdowns: an input-like field with a quiet chevron.
pub struct PickListStyle;

impl pick_list::StyleSheet for PickListStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> pick_list::Appearance {
        pick_list::Appearance {
            text_color: palette().fg_1,
            placeholder_color: palette().fg_3,
            handle_color: palette().fg_3,
            background: Background::Color(palette().bg_input),
            border: Border {
                radius: RADIUS_CONTROL.into(),
                width: 1.0,
                color: palette().border_strong,
            },
        }
    }

    fn hovered(&self, style: &Self::Style) -> pick_list::Appearance {
        pick_list::Appearance {
            border: Border {
                color: palette().border_accent,
                ..self.active(style).border
            },
            ..self.active(style)
        }
    }
}

/// A dropdown's open list.
pub struct MenuStyle;

impl menu::StyleSheet for MenuStyle {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> menu::Appearance {
        menu::Appearance {
            text_color: palette().fg_1,
            background: Background::Color(palette().bg_2),
            border: Border {
                radius: RADIUS_CONTROL.into(),
                width: 1.0,
                color: palette().border_strong,
            },
            selected_text_color: palette().fg_1,
            selected_background: Background::Color(palette().bg_accent_soft),
        }
    }
}

pub fn pick_list_style() -> iced::theme::PickList {
    iced::theme::PickList::Custom(std::rc::Rc::new(PickListStyle), std::rc::Rc::new(MenuStyle))
}

/// Switches: accent when on, a quiet track when off.
pub struct TogglerStyle;

impl toggler::StyleSheet for TogglerStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style, is_active: bool) -> toggler::Appearance {
        toggler::Appearance {
            background: if is_active {
                palette().accent
            } else {
                palette().border_strong
            },
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: Color::WHITE,
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
        }
    }

    fn hovered(&self, style: &Self::Style, is_active: bool) -> toggler::Appearance {
        toggler::Appearance {
            background: if is_active {
                palette().accent_hover
            } else {
                palette().fg_3
            },
            ..self.active(style, is_active)
        }
    }
}

pub fn toggler_style() -> iced::theme::Toggler {
    iced::theme::Toggler::Custom(Box::new(TogglerStyle))
}

/// Sliders: a thin rail, filled in the accent, with a round handle.
pub struct SliderStyle;

impl slider::StyleSheet for SliderStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> slider::Appearance {
        slider::Appearance {
            rail: slider::Rail {
                colors: (palette().accent, palette().border_strong),
                width: 4.0,
                border_radius: 2.0.into(),
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: 8.0 },
                color: palette().bg_2,
                border_width: 2.0,
                border_color: palette().accent,
            },
        }
    }

    fn hovered(&self, style: &Self::Style) -> slider::Appearance {
        let mut appearance = self.active(style);
        appearance.handle.border_color = palette().accent_hover;
        appearance
    }

    fn dragging(&self, style: &Self::Style) -> slider::Appearance {
        let mut appearance = self.active(style);
        appearance.handle.color = palette().accent;
        appearance
    }
}

pub fn slider_style() -> iced::theme::Slider {
    iced::theme::Slider::Custom(Box::new(SliderStyle))
}

pub struct CheckboxStyle;

impl checkbox::StyleSheet for CheckboxStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style, is_checked: bool) -> checkbox::Appearance {
        checkbox::Appearance {
            background: Background::Color(if is_checked {
                palette().accent
            } else {
                palette().bg_input
            }),
            icon_color: palette().fg_on_accent,
            border: Border {
                radius: 4.0.into(),
                width: 1.0,
                color: if is_checked {
                    palette().accent
                } else {
                    palette().border_strong
                },
            },
            text_color: Some(palette().fg_1),
        }
    }

    fn hovered(&self, style: &Self::Style, is_checked: bool) -> checkbox::Appearance {
        checkbox::Appearance {
            border: Border {
                color: palette().border_accent,
                ..self.active(style, is_checked).border
            },
            ..self.active(style, is_checked)
        }
    }
}

pub fn checkbox_style() -> iced::theme::Checkbox {
    iced::theme::Checkbox::Custom(Box::new(CheckboxStyle))
}

pub struct RadioStyle;

impl radio::StyleSheet for RadioStyle {
    type Style = Theme;

    fn active(&self, _style: &Self::Style, is_selected: bool) -> radio::Appearance {
        radio::Appearance {
            background: Background::Color(palette().bg_input),
            dot_color: palette().accent,
            border_width: 1.0,
            border_color: if is_selected {
                palette().accent
            } else {
                palette().border_strong
            },
            text_color: Some(palette().fg_1),
        }
    }

    fn hovered(&self, style: &Self::Style, is_selected: bool) -> radio::Appearance {
        radio::Appearance {
            border_color: palette().border_accent,
            ..self.active(style, is_selected)
        }
    }
}

pub fn radio_style() -> iced::theme::Radio {
    iced::theme::Radio::Custom(Box::new(RadioStyle))
}

// --- Surfaces for the polished screens ---

/// A segmented control's track (Settings tabs).
pub struct SegmentTrack;

impl container::StyleSheet for SegmentTrack {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            background: Some(Background::Color(palette().bg_1)),
            border: Border {
                color: palette().border_hairline,
                width: 1.0,
                radius: (RADIUS_CONTROL + 2.0).into(),
            },
            ..Default::default()
        }
    }
}

/// One segment: the selected one is lifted onto the card surface.
pub enum SegmentButton {
    Selected,
    Unselected,
}

impl button::StyleSheet for SegmentButton {
    type Style = Theme;

    fn active(&self, _style: &Self::Style) -> button::Appearance {
        match self {
            SegmentButton::Selected => button::Appearance {
                background: Some(Background::Color(palette().bg_3)),
                text_color: palette().fg_1,
                border: Border {
                    radius: RADIUS_CONTROL.into(),
                    width: 1.0,
                    color: palette().border_strong,
                },
                ..Default::default()
            },
            SegmentButton::Unselected => button::Appearance {
                background: None,
                text_color: palette().fg_2,
                border: Border {
                    radius: RADIUS_CONTROL.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }

    fn hovered(&self, style: &Self::Style) -> button::Appearance {
        match self {
            SegmentButton::Selected => self.active(style),
            SegmentButton::Unselected => button::Appearance {
                text_color: palette().fg_1,
                ..self.active(style)
            },
        }
    }
}

/// A rounded square behind a large icon (file types, states).
pub struct Tile(pub Color);

impl container::StyleSheet for Tile {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            background: Some(Background::Color(self.0)),
            border: Border {
                radius: RADIUS_CARD.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Where a thumbnail sits: a quiet frame that also shows while it loads.
pub struct ThumbnailFrame;

impl container::StyleSheet for ThumbnailFrame {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            background: Some(Background::Color(palette().bg_3)),
            border: Border {
                color: palette().border_hairline,
                width: 1.0,
                radius: RADIUS_CONTROL.into(),
            },
            ..Default::default()
        }
    }
}

/// A card that recedes: empty states and placeholders.
pub struct QuietCard;

impl container::StyleSheet for QuietCard {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            text_color: Some(palette().fg_2),
            background: Some(Background::Color(palette().bg_1)),
            border: Border {
                color: palette().border_hairline,
                width: 1.0,
                radius: RADIUS_CARD.into(),
            },
            ..Default::default()
        }
    }
}

/// A thin divider line.
pub struct Divider;

impl container::StyleSheet for Divider {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> container::Appearance {
        container::Appearance {
            background: Some(Background::Color(palette().border_hairline)),
            ..Default::default()
        }
    }
}

/// `color` at `alpha`: tinted backgrounds for pills and tiles.
pub fn tint(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

pub fn border_strong() -> Color {
    palette().border_strong
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_match_the_token_spec() {
        // tokens/fonts.css: Geist 400/500/600/700 + Geist Mono 400/500/600.
        assert_eq!(font_bytes().len(), 7);
    }

    #[test]
    fn bundled_fonts_are_valid_truetype() {
        for (i, bytes) in font_bytes().iter().enumerate() {
            // TrueType sfnt version 1.0: 00 01 00 00.
            assert_eq!(
                &bytes[0..4],
                &[0x00, 0x01, 0x00, 0x00],
                "font #{i} is not a TrueType binary"
            );
        }
    }

    #[test]
    fn palettes_match_design_tokens() {
        // Spot-check the load-bearing values against tokens/colors.css.
        let as_rgb8 = |c: Color| {
            (
                (c.r * 255.0).round() as u8,
                (c.g * 255.0).round() as u8,
                (c.b * 255.0).round() as u8,
            )
        };
        let dark = &Palette::DARK;
        assert_eq!(as_rgb8(dark.bg_0), (0x0A, 0x09, 0x08)); // --bg-0
        assert_eq!(as_rgb8(dark.fg_1), (0xF4, 0xF1, 0xEC)); // --fg-1
        assert_eq!(as_rgb8(dark.accent), (0xCF, 0x6F, 0x38)); // --rust-500
        assert_eq!(as_rgb8(dark.data_hot), (0xE9, 0xB4, 0x4C)); // --amber-400
        assert_eq!(as_rgb8(dark.success), (0x3A, 0xAE, 0x6F)); // --success-500
        assert_eq!(as_rgb8(dark.warning), (0xD9, 0x9A, 0x2B)); // --warning-500
        assert_eq!(as_rgb8(dark.danger), (0xD9, 0x50, 0x3B)); // --danger-500
                                                              // [data-theme="light"]
        let light = &Palette::LIGHT;
        assert_eq!(as_rgb8(light.bg_0), (0xF6, 0xF3, 0xEE)); // --bg-0
        assert_eq!(as_rgb8(light.fg_1), (0x22, 0x1E, 0x19)); // --fg-1
        assert_eq!(as_rgb8(light.fg_3), (0x8A, 0x83, 0x78)); // --fg-3
        assert_eq!(as_rgb8(light.accent), (0xA9, 0x57, 0x2B)); // --accent: rust-600
                                                               // --data-hot is amber-500, too faint on white; the light --warning-400.
        assert_eq!(as_rgb8(light.data_hot), (0xB5, 0x7F, 0x1B));
        assert_eq!(as_rgb8(light.success), (0x2E, 0x9A, 0x60)); // --success-400
        assert_eq!(as_rgb8(light.warning), (0xB5, 0x7F, 0x1B)); // --warning-400
        assert_eq!(as_rgb8(light.danger_400), (0xC9, 0x43, 0x2F)); // --danger-400
    }

    /// Text stays readable on both palettes' window and cards (WCAG AA:
    /// 4.5:1 for body text, 3:1 for labels and status words).
    #[test]
    fn text_meets_contrast_on_both_palettes() {
        fn luminance(c: Color) -> f32 {
            let lin = |v: f32| {
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
        }
        let contrast = |a: Color, b: Color| {
            let (hi, lo) = {
                let (x, y) = (luminance(a), luminance(b));
                if x > y {
                    (x, y)
                } else {
                    (y, x)
                }
            };
            (hi + 0.05) / (lo + 0.05)
        };
        for p in [&Palette::DARK, &Palette::LIGHT] {
            // Body text: 4.5:1. Labels and status words (short, never the
            // only cue): 3:1.
            let text = [
                (p.fg_1, "fg-1", 4.5),
                (p.fg_2, "fg-2", 4.5),
                (p.fg_3, "fg-3", 3.0),
                (p.accent, "accent", 3.0),
                (p.data_hot, "data-hot", 3.0),
                (p.success, "success", 3.0),
                (p.warning, "warning", 3.0),
                (p.danger, "danger", 3.0),
                (p.danger_400, "danger-400", 3.0),
            ];
            for (fg, name, needed) in text {
                for bg in [p.bg_0, p.bg_2] {
                    let c = contrast(fg, bg);
                    assert!(c >= needed, "{}: {name} contrast {c:.2}", p.name);
                }
            }
        }
    }
}
