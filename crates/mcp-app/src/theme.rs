use cpui::{Appearance, Color, Theme};
use mcp_core::domain::ThemeMode;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SemanticPalette {
    pub sidebar_bg: Color,
    pub row_hover: Color,
    pub row_active: Color,
    pub text_tertiary: Color,
    pub status_ok: Color,
    pub status_err: Color,
    pub status_warn: Color,
    pub status_idle: Color,
    pub code_bg: Color,
}

pub fn light_theme() -> Theme {
    Theme {
        background: Color::hex(0xffffff),
        surface: Color::hex(0xffffff),
        muted: Color::hex(0xf6f6f4),
        border: Color::hex(0xe5e5e1),
        border_strong: Color::hex(0xd0d0ca),
        foreground: Color::hex(0x141413),
        muted_foreground: Color::hex(0x575753),
        accent: Color::hex(0x18181b),
        accent_hover: Color::hex(0x27272a),
        accent_active: Color::hex(0x09090b),
        accent_foreground: Color::hex(0xfafafa),
        secondary: Color::hex(0xefefec),
        secondary_foreground: Color::hex(0x141413),
        ring: Color::hex(0x18181b).alpha(0.22),
        selection: Color::hex(0x18181b).alpha(0.14),
        success: Color::hex(0x15803d),
        danger: Color::hex(0xdc2626),
        warning: Color::hex(0xb45309),
        tooltip: Color::hex(0x141413),
        tooltip_foreground: Color::hex(0xfafafa),
        radius_sm: 3.0,
        radius: 5.0,
        radius_lg: 8.0,
        ..Theme::light()
    }
}

pub fn dark_theme() -> Theme {
    Theme {
        background: Color::hex(0x141416),
        surface: Color::hex(0x141416),
        muted: Color::hex(0x0f0f11),
        border: Color::hex(0x232328),
        border_strong: Color::hex(0x32323a),
        foreground: Color::hex(0xf4f4f5),
        muted_foreground: Color::hex(0xa1a1aa),
        accent: Color::hex(0xf4f4f5),
        accent_hover: Color::hex(0xe4e4e7),
        accent_active: Color::hex(0xd4d4d8),
        accent_foreground: Color::hex(0x09090b),
        secondary: Color::hex(0x232328),
        secondary_foreground: Color::hex(0xf4f4f5),
        ring: Color::hex(0xf4f4f5).alpha(0.28),
        selection: Color::hex(0xf4f4f5).alpha(0.20),
        success: Color::hex(0x22c55e),
        danger: Color::hex(0xef4444),
        warning: Color::hex(0xf59e0b),
        tooltip: Color::hex(0xf4f4f5),
        tooltip_foreground: Color::hex(0x09090b),
        radius_sm: 3.0,
        radius: 5.0,
        radius_lg: 8.0,
        ..Theme::dark()
    }
}

pub fn to_appearance(mode: ThemeMode) -> Appearance {
    match mode {
        ThemeMode::System => Appearance::System,
        ThemeMode::Light => Appearance::Light,
        ThemeMode::Dark => Appearance::Dark,
    }
}

pub fn semantic_colors(is_dark: bool) -> SemanticPalette {
    if is_dark {
        SemanticPalette {
            sidebar_bg: Color::hex(0x0f0f11),
            row_hover: Color::hex(0x1b1b1f),
            row_active: Color::hex(0x232328),
            text_tertiary: Color::hex(0x686872),
            status_ok: Color::hex(0x22c55e),
            status_err: Color::hex(0xef4444),
            status_warn: Color::hex(0xf59e0b),
            status_idle: Color::hex(0x52525b),
            code_bg: Color::hex(0x0f0f11),
        }
    } else {
        SemanticPalette {
            sidebar_bg: Color::hex(0xf6f6f4),
            row_hover: Color::hex(0xefefec),
            row_active: Color::hex(0xe8e8e4),
            text_tertiary: Color::hex(0x8c8c86),
            status_ok: Color::hex(0x15803d),
            status_err: Color::hex(0xdc2626),
            status_warn: Color::hex(0xb45309),
            status_idle: Color::hex(0xa8a8a2),
            code_bg: Color::hex(0xfafaf8),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_violet_like(c: Color) -> bool {
        let max = c.r.max(c.g).max(c.b);
        let min = c.r.min(c.g).min(c.b);
        let chroma = max - min;
        chroma > 0.12 && c.b > c.g + 0.08 && c.r > c.g + 0.04
    }

    #[test]
    fn light_and_dark_themes_use_architectural_neutral_tokens_without_violet() {
        let light = light_theme();
        assert!(!light.is_dark());
        assert_eq!(light.background, Color::hex(0xffffff));
        assert_eq!(light.surface, Color::hex(0xffffff));
        assert_eq!(light.muted, Color::hex(0xf6f6f4));
        assert_eq!(light.border, Color::hex(0xe5e5e1));
        assert_eq!(light.border_strong, Color::hex(0xd0d0ca));
        assert_eq!(light.foreground, Color::hex(0x141413));
        assert_eq!(light.muted_foreground, Color::hex(0x575753));
        assert_eq!(light.accent, Color::hex(0x18181b));
        assert_eq!(light.accent_hover, Color::hex(0x27272a));
        assert_eq!(light.accent_active, Color::hex(0x09090b));
        assert_eq!(light.accent_foreground, Color::hex(0xfafafa));
        assert_eq!(light.ring, Color::hex(0x18181b).alpha(0.22));
        assert_eq!(light.selection, Color::hex(0x18181b).alpha(0.14));
        assert_eq!(light.success, Color::hex(0x15803d));
        assert_eq!(light.danger, Color::hex(0xdc2626));
        assert_eq!(light.warning, Color::hex(0xb45309));
        assert_eq!(
            (light.radius_sm, light.radius, light.radius_lg),
            (3.0, 5.0, 8.0)
        );

        let dark = dark_theme();
        assert!(dark.is_dark());
        assert_eq!(dark.background, Color::hex(0x141416));
        assert_eq!(dark.surface, Color::hex(0x141416));
        assert_eq!(dark.muted, Color::hex(0x0f0f11));
        assert_eq!(dark.border, Color::hex(0x232328));
        assert_eq!(dark.border_strong, Color::hex(0x32323a));
        assert_eq!(dark.foreground, Color::hex(0xf4f4f5));
        assert_eq!(dark.muted_foreground, Color::hex(0xa1a1aa));
        assert_eq!(dark.accent, Color::hex(0xf4f4f5));
        assert_eq!(dark.accent_hover, Color::hex(0xe4e4e7));
        assert_eq!(dark.accent_active, Color::hex(0xd4d4d8));
        assert_eq!(dark.accent_foreground, Color::hex(0x09090b));
        assert_eq!(dark.ring, Color::hex(0xf4f4f5).alpha(0.28));
        assert_eq!(dark.selection, Color::hex(0xf4f4f5).alpha(0.20));
        assert_eq!(dark.success, Color::hex(0x22c55e));
        assert_eq!(dark.danger, Color::hex(0xef4444));
        assert_eq!(dark.warning, Color::hex(0xf59e0b));
        assert_eq!(
            (dark.radius_sm, dark.radius, dark.radius_lg),
            (3.0, 5.0, 8.0)
        );

        for theme in [light, dark] {
            for color in [
                theme.background,
                theme.surface,
                theme.muted,
                theme.border,
                theme.border_strong,
                theme.foreground,
                theme.muted_foreground,
                theme.accent,
                theme.accent_hover,
                theme.accent_active,
                theme.accent_foreground,
                theme.ring,
                theme.selection,
                theme.success,
                theme.danger,
                theme.warning,
            ] {
                assert!(!is_violet_like(color), "unexpected violet token: {color:?}");
            }
        }
    }

    #[test]
    fn to_appearance_maps_all_theme_modes() {
        assert_eq!(to_appearance(ThemeMode::System), Appearance::System);
        assert_eq!(to_appearance(ThemeMode::Light), Appearance::Light);
        assert_eq!(to_appearance(ThemeMode::Dark), Appearance::Dark);
    }

    #[test]
    fn semantic_colors_distinguish_light_and_dark_chrome() {
        let light = semantic_colors(false);
        let dark = semantic_colors(true);
        assert_eq!(light.sidebar_bg, Color::hex(0xf6f6f4));
        assert_eq!(light.text_tertiary, Color::hex(0x8c8c86));
        assert_eq!(dark.sidebar_bg, Color::hex(0x0f0f11));
        assert_eq!(dark.text_tertiary, Color::hex(0x686872));
        assert_ne!(light.code_bg, dark.code_bg);
        assert_ne!(light.row_hover, dark.row_hover);
        assert_ne!(light.row_active, dark.row_active);
        for palette in [light, dark] {
            for color in [
                palette.sidebar_bg,
                palette.row_hover,
                palette.row_active,
                palette.text_tertiary,
                palette.status_ok,
                palette.status_err,
                palette.status_warn,
                palette.status_idle,
                palette.code_bg,
            ] {
                assert!(!is_violet_like(color), "unexpected violet token: {color:?}");
            }
        }
    }
}
