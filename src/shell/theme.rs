//! Theme engine: semantic colors, surface modes, card borders, and built-in
//! presets for the interactive TUI.

use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Borders};

use crate::config::{CardStyle, SurfaceMode, UiConfig};

/// Semantic color palette for the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    pub description: &'static str,
    pub accent: Color,
    pub accent_fg: Color,
    pub surface_bg: Color,
    pub border: Color,
    pub border_muted: Color,
    pub text: Color,
    pub dim: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
    pub user_badge: Color,
    pub assistant_badge: Color,
}

pub const COREWAVE_DARK: Theme = Theme {
    name: "corewave-dark",
    description: "Default CoreWave cyan/magenta palette on dark or transparent terminal",
    accent: Color::Cyan,
    accent_fg: Color::Black,
    surface_bg: Color::Rgb(16, 20, 28),
    border: Color::Cyan,
    border_muted: Color::DarkGray,
    text: Color::Reset,
    dim: Color::DarkGray,
    ok: Color::Green,
    warn: Color::Yellow,
    err: Color::Red,
    user_badge: Color::Cyan,
    assistant_badge: Color::Magenta,
};

pub const GENTLE: Theme = Theme {
    name: "gentle",
    description: "Official Gentle Steel-blue & warm gold palette on deep slate",
    accent: Color::Rgb(127, 180, 202),
    accent_fg: Color::Rgb(6, 8, 15),
    surface_bg: Color::Rgb(6, 8, 15),
    border: Color::Rgb(127, 180, 202),
    border_muted: Color::Rgb(49, 51, 66),
    text: Color::Rgb(243, 246, 249),
    dim: Color::Rgb(92, 97, 112),
    ok: Color::Rgb(183, 204, 133),
    warn: Color::Rgb(222, 186, 135),
    err: Color::Rgb(203, 124, 148),
    user_badge: Color::Rgb(127, 180, 202),
    assistant_badge: Color::Rgb(224, 193, 90),
};

pub const GENTLE_NEON: Theme = Theme {
    name: "gentle-neon",
    description: "Electric cyan, purple, and hot-pink neon accents",
    accent: Color::Rgb(0, 240, 255),
    accent_fg: Color::Rgb(10, 12, 20),
    surface_bg: Color::Rgb(14, 16, 28),
    border: Color::Rgb(189, 147, 249),
    border_muted: Color::Rgb(86, 95, 137),
    text: Color::Rgb(224, 232, 255),
    dim: Color::Rgb(118, 128, 168),
    ok: Color::Rgb(80, 250, 123),
    warn: Color::Rgb(241, 250, 140),
    err: Color::Rgb(255, 85, 85),
    user_badge: Color::Rgb(0, 240, 255),
    assistant_badge: Color::Rgb(255, 121, 198),
};

pub const ROSE_CUTE: Theme = Theme {
    name: "rose-cute",
    description: "Gentleman Cute: soft rose, active pink, mint, and champagne",
    accent: Color::Rgb(240, 149, 200),
    accent_fg: Color::Rgb(6, 4, 7),
    surface_bg: Color::Rgb(6, 4, 7),
    border: Color::Rgb(255, 177, 221),
    border_muted: Color::Rgb(86, 48, 64),
    text: Color::Rgb(246, 239, 243),
    dim: Color::Rgb(167, 142, 155),
    ok: Color::Rgb(180, 231, 199),
    warn: Color::Rgb(242, 184, 109),
    err: Color::Rgb(255, 113, 143),
    user_badge: Color::Rgb(240, 149, 200),
    assistant_badge: Color::Rgb(224, 194, 122),
};

pub const GENTLE_SEXY: Theme = Theme {
    name: "gentle-sexy",
    description: "Gentleman Sexy: hot magenta, violet, and champagne on obsidian",
    accent: Color::Rgb(244, 56, 136),
    accent_fg: Color::Rgb(6, 4, 7),
    surface_bg: Color::Rgb(6, 4, 7),
    border: Color::Rgb(255, 79, 154),
    border_muted: Color::Rgb(86, 48, 64),
    text: Color::Rgb(246, 239, 243),
    dim: Color::Rgb(167, 142, 155),
    ok: Color::Rgb(210, 203, 208),
    warn: Color::Rgb(242, 184, 109),
    err: Color::Rgb(255, 113, 143),
    user_badge: Color::Rgb(244, 56, 136),
    assistant_badge: Color::Rgb(196, 155, 255),
};

pub const MINIMAL_MONO: Theme = Theme {
    name: "minimal-mono",
    description: "Crisp monochrome chrome with minimal visual noise",
    accent: Color::White,
    accent_fg: Color::Black,
    surface_bg: Color::Rgb(18, 18, 18),
    border: Color::Gray,
    border_muted: Color::DarkGray,
    text: Color::Reset,
    dim: Color::DarkGray,
    ok: Color::White,
    warn: Color::Gray,
    err: Color::Red,
    user_badge: Color::White,
    assistant_badge: Color::Gray,
};

pub const PRESETS: &[Theme] = &[
    COREWAVE_DARK,
    GENTLE,
    GENTLE_NEON,
    ROSE_CUTE,
    GENTLE_SEXY,
    MINIMAL_MONO,
];

impl Theme {
    pub fn by_name(name: &str) -> Option<Self> {
        PRESETS
            .iter()
            .copied()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
    }

    pub fn resolve(name: &str) -> Self {
        Self::by_name(name).unwrap_or(COREWAVE_DARK)
    }

    #[cfg(test)]
    pub fn bg(&self, surface: SurfaceMode) -> Color {
        match surface {
            SurfaceMode::Transparent => Color::Reset,
            SurfaceMode::Tinted => self.surface_bg,
        }
    }

    pub fn base_style(&self, surface: SurfaceMode) -> Style {
        let style = Style::new().fg(self.text);
        match surface {
            SurfaceMode::Transparent => style,
            SurfaceMode::Tinted => style.bg(self.surface_bg),
        }
    }

    pub fn dim_style(&self) -> Style {
        Style::new().fg(self.dim)
    }

    pub fn input_block(
        &self,
        style: CardStyle,
        surface: SurfaceMode,
        active: bool,
    ) -> Block<'static> {
        let border_color = if active {
            self.border
        } else {
            self.border_muted
        };
        let block = match style {
            CardStyle::Rounded => Block::bordered().border_type(BorderType::Rounded),
            CardStyle::Float => Block::new()
                .borders(Borders::LEFT)
                .border_type(BorderType::Thick),
            CardStyle::Plain => Block::bordered().border_type(BorderType::Plain),
        };
        let block = block.border_style(Style::new().fg(border_color));
        match surface {
            SurfaceMode::Transparent => block,
            SurfaceMode::Tinted => block.style(self.base_style(surface)),
        }
    }

    pub fn panel_block(
        &self,
        style: CardStyle,
        surface: SurfaceMode,
        border_color: Color,
    ) -> Block<'static> {
        let border_type = match style {
            CardStyle::Plain => BorderType::Plain,
            CardStyle::Rounded | CardStyle::Float => BorderType::Rounded,
        };
        Block::bordered()
            .border_type(border_type)
            .border_style(Style::new().fg(border_color))
            .style(self.base_style(surface))
    }
}

/// Formats the current theme settings and available presets for `/theme`.
pub fn describe(ui: &UiConfig) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Current theme: {} (surface={}, style={}, density={}, rail={})\n\nAvailable presets:\n",
        ui.theme,
        ui.surface,
        ui.card_style,
        ui.density,
        if ui.show_rail { "on" } else { "off" }
    ));
    for preset in PRESETS {
        let marker = if preset.name == ui.theme { "*" } else { " " };
        out.push_str(&format!(
            "  {marker} {:<14} {}\n",
            preset.name, preset.description
        ));
    }
    out.push_str(
        "\nUsage:\n  \
         /theme <preset>\n  \
         /theme surface <transparent|tinted>\n  \
         /theme style <rounded|float|plain>\n  \
         /theme density <comfortable|compact>",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_all_presets_and_falls_back_to_corewave_dark() {
        for preset in PRESETS {
            assert_eq!(Theme::by_name(preset.name), Some(*preset));
            assert_eq!(Theme::resolve(preset.name).name, preset.name);
        }
        assert_eq!(Theme::by_name("nonexistent"), None);
        assert_eq!(Theme::resolve("nonexistent").name, COREWAVE_DARK.name);
    }

    #[test]
    fn bg_respects_surface_mode() {
        assert_eq!(GENTLE_NEON.bg(SurfaceMode::Transparent), Color::Reset);
        assert_eq!(GENTLE_NEON.bg(SurfaceMode::Tinted), GENTLE_NEON.surface_bg);
    }

    #[test]
    fn describe_lists_active_settings_and_all_presets() {
        let ui = UiConfig::default();
        let text = describe(&ui);
        assert!(text.contains("Current theme: corewave-dark"));
        assert!(text.contains("surface=transparent"));
        assert!(text.contains("style=rounded"));
        assert!(text.contains("density=comfortable"));
        for preset in PRESETS {
            assert!(text.contains(preset.name));
        }
    }
}
