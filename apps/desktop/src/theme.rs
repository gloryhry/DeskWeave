//! Semantic colors shared by the desktop panels and settings surfaces.

use deskweave_core::ThemeMode;
use deskweave_render::Color;

pub const PALETTE: [&str; 8] = [
    "#FC4A46", "#FF890E", "#F4D620", "#4DBF68", "#029DA1", "#0A7CDF", "#A74FC7", "#B9BFCD",
];

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub is_dark: bool,
    pub card_tint: Color,
    pub card_border: Color,
    pub card_shadow_alpha: f32,
    pub divider: Color,
    pub ink: Color,
    pub muted: Color,
    pub dimmed: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub accent_border: Color,
    pub hover_fill: Color,
    pub selected_fill: Color,
    pub selected_border: Color,
    pub scrollbar_thumb: Color,
    pub scrollbar_thumb_hover: Color,
    pub splitter_pill: Color,
    pub splitter_pill_active: Color,
    pub weekend_text: Color,
    pub holiday_off_bg: Color,
    pub holiday_off_badge: Color,
    pub holiday_work_bg: Color,
    pub holiday_work_badge: Color,
    pub today_fill: Color,
    pub today_text: Color,
    pub todo_pending_dot: Color,
    pub todo_done_dot: Color,
    pub note_dot: Color,
    pub pill_track: Color,
    pub pill_border: Color,
    pub pill_active_bg: Color,
    pub pill_active_text: Color,
    pub badge_text: Color,
    pub settings_sidebar_bg: Color,
    pub settings_content_bg: Color,
    pub settings_card_bg: Color,
    pub settings_card_border: Color,
    pub settings_nav_hover: Color,
    pub settings_nav_active: Color,
    pub settings_control_bg: Color,
    pub settings_control_hover: Color,
    pub settings_control_border: Color,
    pub settings_primary_btn: Color,
    pub settings_primary_btn_hover: Color,
    pub settings_primary_text: Color,
    pub settings_danger: Color,
    pub settings_danger_bg: Color,
    pub badge_folder_bg: Color,
    pub badge_virtual_bg: Color,
    /// Win32 COLORREF values (0x00BBGGRR), used by native edit controls.
    pub edit_bg_rgb: u32,
    pub edit_text_rgb: u32,
    pub memo_edit_bg_rgb: u32,
    pub memo_edit_text_rgb: u32,
}

impl Theme {
    pub fn resolve(mode: ThemeMode, system_dark: bool, panel_opacity: f32) -> Self {
        let is_dark = match mode {
            ThemeMode::System => system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        let opacity = if panel_opacity.is_finite() {
            panel_opacity.clamp(0.20, 1.0)
        } else {
            0.78
        };
        let accent = hex(if is_dark { "#4DA3FF" } else { "#066BC5" });
        let ink = hex(if is_dark { "#F3F4F6" } else { "#111827" });
        let white = hex("#FFFFFF");
        let (card, sidebar, content, control) = if is_dark {
            ("#212832", "#1D232A", "#151A21", "#303640")
        } else {
            ("#FFFFFF", "#E9ECEF", "#F2F6FA", "#FFFFFF")
        };
        let card = hex(card);
        let control = hex(control);
        Self {
            is_dark,
            card_tint: if is_dark {
                [0.09, 0.14, 0.18, opacity * 0.88]
            } else {
                [0.91, 0.96, 1.0, opacity * 0.78]
            },
            card_border: if is_dark {
                [0.71, 0.77, 0.82, 0.38]
            } else {
                alpha(white, 0.72)
            },
            card_shadow_alpha: if is_dark { 0.24 } else { 0.10 },
            divider: alpha(ink, if is_dark { 0.10 } else { 0.08 }),
            ink,
            muted: hex(if is_dark { "#9CA3AF" } else { "#5A6572" }),
            dimmed: hex(if is_dark { "#64748B" } else { "#8C96A3" }),
            accent,
            accent_soft: alpha(accent, if is_dark { 0.18 } else { 0.10 }),
            accent_border: alpha(accent, 0.42),
            hover_fill: alpha(ink, if is_dark { 0.08 } else { 0.05 }),
            selected_fill: alpha(accent, if is_dark { 0.20 } else { 0.11 }),
            selected_border: alpha(accent, 0.60),
            scrollbar_thumb: alpha(ink, 0.22),
            scrollbar_thumb_hover: alpha(ink, 0.40),
            splitter_pill: alpha(ink, 0.18),
            splitter_pill_active: accent,
            weekend_text: hex(if is_dark { "#F87171" } else { "#A8383B" }),
            holiday_off_bg: alpha(hex("#FC4A46"), if is_dark { 0.16 } else { 0.08 }),
            holiday_off_badge: hex(if is_dark { "#AF2C34" } else { "#B94A48" }),
            holiday_work_bg: alpha(accent, if is_dark { 0.14 } else { 0.07 }),
            holiday_work_badge: hex(if is_dark { "#4B5563" } else { "#64748B" }),
            today_fill: accent,
            today_text: white,
            todo_pending_dot: accent,
            todo_done_dot: hex(if is_dark { "#4ADE80" } else { "#1F9D55" }),
            note_dot: hex(if is_dark { "#FBBF24" } else { "#D97706" }),
            pill_track: alpha(ink, if is_dark { 0.08 } else { 0.045 }),
            pill_border: alpha(ink, if is_dark { 0.10 } else { 0.06 }),
            pill_active_bg: if is_dark { hex("#434C5B") } else { white },
            pill_active_text: ink,
            badge_text: white,
            settings_sidebar_bg: hex(sidebar),
            settings_content_bg: hex(content),
            settings_card_bg: card,
            settings_card_border: hex(if is_dark { "#323B48" } else { "#E3EBED" }),
            settings_nav_hover: alpha(ink, 0.05),
            settings_nav_active: hex(if is_dark { "#2A3442" } else { "#DFE8EF" }),
            settings_control_bg: control,
            settings_control_hover: if is_dark {
                hex("#3B4350")
            } else {
                hex("#F5F8FD")
            },
            settings_control_border: alpha(ink, if is_dark { 0.17 } else { 0.13 }),
            settings_primary_btn: hex(if is_dark { "#2B82E6" } else { "#086BBE" }),
            settings_primary_btn_hover: if is_dark {
                hex("#67A7FA")
            } else {
                hex("#1766D5")
            },
            settings_primary_text: white,
            settings_danger: hex(if is_dark { "#FF8784" } else { "#D94342" }),
            settings_danger_bg: alpha(hex("#FC4A46"), if is_dark { 0.16 } else { 0.08 }),
            badge_folder_bg: hex("#0566B7"),
            badge_virtual_bg: hex("#2F989E"),
            edit_bg_rgb: colorref(control),
            edit_text_rgb: colorref(ink),
            memo_edit_bg_rgb: colorref(card),
            memo_edit_text_rgb: colorref(ink),
        }
    }
}

/// Parse a CSS-style RGB/RGBA hex string. Invalid colors are transparent.
pub fn hex(value: &str) -> Color {
    let value = value.strip_prefix('#').unwrap_or(value);
    let byte = |range| u8::from_str_radix(&value[range], 16).ok();
    if !value.is_ascii() {
        return [0.0; 4];
    }
    match value.len() {
        6 | 8 => {
            let Some(r) = byte(0..2) else { return [0.0; 4] };
            let Some(g) = byte(2..4) else { return [0.0; 4] };
            let Some(b) = byte(4..6) else { return [0.0; 4] };
            let a = if value.len() == 8 {
                let Some(a) = byte(6..8) else { return [0.0; 4] };
                a
            } else {
                255
            };
            [
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
                a as f32 / 255.0,
            ]
        }
        _ => [0.0; 4],
    }
}

/// Return a color with the requested absolute opacity.
pub fn alpha(mut color: Color, opacity: f32) -> Color {
    color[3] = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    color
}

fn colorref(color: Color) -> u32 {
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u32;
    byte(color[0]) | (byte(color[1]) << 8) | (byte(color[2]) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_modes_override_system_preference() {
        assert!(!Theme::resolve(ThemeMode::Light, true, 0.78).is_dark);
        assert!(Theme::resolve(ThemeMode::Dark, false, 0.78).is_dark);
        assert!(Theme::resolve(ThemeMode::System, true, 0.78).is_dark);
        assert!(!Theme::resolve(ThemeMode::System, false, 0.78).is_dark);
    }

    #[test]
    fn card_opacity_is_independent_from_text_and_controls() {
        let theme = Theme::resolve(ThemeMode::Dark, false, 0.2);
        assert_eq!(theme.card_tint[3], 0.2 * 0.88);
        assert_eq!(theme.ink[3], 1.0);
        assert_eq!(theme.settings_card_bg[3], 1.0);
        assert_eq!(
            Theme::resolve(ThemeMode::Light, false, f32::NAN).card_tint[3],
            0.78 * 0.78
        );
    }

    #[test]
    fn palette_and_native_edit_colors_match_rgb_order() {
        assert_eq!(PALETTE.len(), 8);
        assert_eq!(
            hex(PALETTE[0]),
            [252.0 / 255.0, 74.0 / 255.0, 70.0 / 255.0, 1.0]
        );
        assert_eq!(colorref(hex("#123456")), 0x00563412);
        assert_eq!(hex("invalid"), [0.0; 4]);
        assert_eq!(hex("#é3456"), [0.0; 4]);
        assert_eq!(hex("#12345680")[3], 128.0 / 255.0);
    }
}
