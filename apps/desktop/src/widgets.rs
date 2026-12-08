//! Stateless custom-painted controls. Interaction belongs to their owning pane.

use crate::{layout, theme::Theme};
use deskweave_render::{Canvas, Color, FontWeight, Glyph, Rect, TextAlign, TextStyle, VAlign};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetState {
    pub hovered: bool,
    pub pressed: bool,
    pub disabled: bool,
    pub focused: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    #[default]
    Secondary,
    Ghost,
    Danger,
}

pub fn draw_toggle(canvas: &mut Canvas, theme: &Theme, rect: Rect, on: bool, state: WidgetState) {
    let h = rect.height().min(24.0);
    let w = rect.width().min(42.0);
    let left = rect.left + (rect.width() - w) / 2.0;
    let top = rect.top + (rect.height() - h) / 2.0;
    let track = Rect::new(left, top, left + w, top + h);
    let background = if on {
        if state.hovered && !state.disabled {
            theme.settings_primary_btn_hover
        } else {
            theme.settings_primary_btn
        }
    } else if state.hovered && !state.disabled {
        theme.settings_control_hover
    } else {
        theme.pill_track
    };
    canvas.round_rect(track, h / 2.0, enabled_color(background, state));
    if !on {
        canvas.stroke_round_rect(
            track.inset(0.5),
            h / 2.0,
            1.0,
            enabled_color(theme.settings_control_border, state),
        );
    }
    let radius = (h / 2.0 - 3.0).max(0.0);
    let cx = if on {
        track.right - h / 2.0
    } else {
        track.left + h / 2.0
    };
    canvas.fill_circle(
        cx,
        track.top + h / 2.0,
        radius,
        enabled_color(theme.settings_primary_text, state),
    );
    focus_ring(canvas, theme, track, h / 2.0, state);
}

pub fn draw_button(
    canvas: &mut Canvas,
    theme: &Theme,
    rect: Rect,
    label: &str,
    glyph: Option<Glyph>,
    kind: ButtonKind,
    state: WidgetState,
) {
    let interactive = !state.disabled && (state.hovered || state.pressed);
    let (background, foreground, border) = match kind {
        ButtonKind::Primary => (
            if interactive {
                theme.settings_primary_btn_hover
            } else {
                theme.settings_primary_btn
            },
            theme.settings_primary_text,
            None,
        ),
        ButtonKind::Secondary => (
            if interactive {
                theme.settings_control_hover
            } else {
                theme.settings_control_bg
            },
            theme.ink,
            Some(theme.settings_control_border),
        ),
        ButtonKind::Ghost => (
            if interactive {
                theme.hover_fill
            } else {
                [0.0; 4]
            },
            theme.ink,
            None,
        ),
        ButtonKind::Danger => (
            if interactive {
                with_opacity(theme.settings_danger_bg, 1.5)
            } else {
                theme.settings_danger_bg
            },
            theme.settings_danger,
            None,
        ),
    };
    canvas.round_rect(rect, 8.0, enabled_color(background, state));
    if let Some(border) = border {
        canvas.stroke_round_rect(rect.inset(0.5), 8.0, 1.0, enabled_color(border, state));
    }
    let foreground = enabled_color(foreground, state);
    let horizontal_padding = 6.0_f32.min(rect.width() / 2.0);
    let vertical_padding = 2.0_f32.min(rect.height() / 2.0);
    let mut text_rect = Rect::new(
        rect.left + horizontal_padding,
        rect.top + vertical_padding,
        rect.right - horizontal_padding,
        rect.bottom - vertical_padding,
    );
    if let Some(glyph) = glyph {
        let size = 16.0_f32.min(rect.height() - 8.0).max(0.0);
        let left = if label.is_empty() {
            rect.left + (rect.width() - size) / 2.0
        } else {
            rect.left + 12.0
        };
        let top = rect.top + (rect.height() - size) / 2.0;
        canvas.glyph(
            glyph,
            Rect::new(left, top, left + size, top + size),
            foreground,
            1.5,
        );
        if !label.is_empty() {
            text_rect.left = left + size + 8.0;
        }
    }
    canvas.text_styled(
        label,
        text_rect,
        label_style(13.0, TextAlign::Center),
        foreground,
    );
    focus_ring(canvas, theme, rect, 8.0, state);
}

/// `value` is normalized to 0..=1.
pub fn draw_slider(canvas: &mut Canvas, theme: &Theme, rect: Rect, value: f32, state: WidgetState) {
    let value = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let inset = 7.0_f32.min(rect.width() / 2.0);
    let left = rect.left + inset;
    let right = rect.right - inset;
    let cy = rect.top + rect.height() / 2.0;
    let track = Rect::new(left, cy - 2.0, right, cy + 2.0);
    canvas.round_rect(track, 2.0, enabled_color(theme.pill_track, state));
    let cx = left + (right - left) * value;
    canvas.round_rect(
        Rect::new(left, cy - 2.0, cx, cy + 2.0),
        2.0,
        enabled_color(theme.accent, state),
    );
    let radius = if (state.hovered || state.pressed) && !state.disabled {
        7.0
    } else {
        6.0
    };
    canvas.fill_circle(
        cx,
        cy,
        radius,
        enabled_color(theme.settings_control_bg, state),
    );
    canvas.stroke_circle(cx, cy, radius, 2.0, enabled_color(theme.accent, state));
    if state.focused && !state.disabled {
        canvas.stroke_circle(cx, cy, radius + 3.0, 1.5, theme.accent_border);
    }
}

pub fn draw_segmented_switch(
    canvas: &mut Canvas,
    theme: &Theme,
    rect: Rect,
    labels: &[&str],
    selected: usize,
    state: WidgetState,
) {
    canvas.round_rect(rect, 8.0, enabled_color(theme.pill_track, state));
    canvas.stroke_round_rect(
        rect.inset(0.5),
        8.0,
        1.0,
        enabled_color(theme.pill_border, state),
    );
    if labels.is_empty() {
        return;
    }
    let inner = rect.inset(3.0);
    let width = inner.width() / labels.len() as f32;
    for (index, label) in labels.iter().enumerate() {
        let item = Rect::new(
            inner.left + width * index as f32,
            inner.top,
            inner.left + width * (index + 1) as f32,
            inner.bottom,
        );
        let active = index == selected;
        if active {
            canvas.round_rect(item, 6.0, enabled_color(theme.pill_active_bg, state));
        }
        canvas.text_styled(
            label,
            item.inset(3.0),
            label_style(12.0, TextAlign::Center),
            enabled_color(
                if active {
                    theme.pill_active_text
                } else {
                    theme.muted
                },
                state,
            ),
        );
    }
    focus_ring(canvas, theme, rect, 8.0, state);
}

pub fn draw_dropdown(
    canvas: &mut Canvas,
    theme: &Theme,
    rect: Rect,
    label: &str,
    state: WidgetState,
) {
    canvas.round_rect(
        rect,
        8.0,
        enabled_color(
            if state.hovered {
                theme.settings_control_hover
            } else {
                theme.settings_control_bg
            },
            state,
        ),
    );
    canvas.stroke_round_rect(
        rect.inset(0.5),
        8.0,
        1.0,
        enabled_color(theme.settings_control_border, state),
    );
    let chevron = Rect::new(
        rect.right - 28.0,
        rect.top + (rect.height() - 14.0) / 2.0,
        rect.right - 14.0,
        rect.top + (rect.height() + 14.0) / 2.0,
    );
    canvas.glyph(
        Glyph::ChevronDown,
        chevron,
        enabled_color(theme.muted, state),
        1.5,
    );
    canvas.text_styled(
        label,
        Rect::new(rect.left + 12.0, rect.top, chevron.left - 8.0, rect.bottom),
        label_style(13.0, TextAlign::Left),
        enabled_color(theme.ink, state),
    );
    focus_ring(canvas, theme, rect, 8.0, state);
}

pub fn draw_badge(canvas: &mut Canvas, theme: &Theme, rect: Rect, label: &str, background: Color) {
    canvas.round_rect(rect, 5.0, background);
    let mut style = label_style(10.0, TextAlign::Center);
    style.weight = FontWeight::SemiBold;
    canvas.text_styled(label, rect.inset(2.0), style, theme.badge_text);
}

/// Paint a scrollbar inside `track`. Returns the exact thumb hit rectangle.
pub fn draw_scrollbar(
    canvas: &mut Canvas,
    theme: &Theme,
    track: Rect,
    content_h: f32,
    scroll_y: f32,
    hovered: bool,
    alpha: f32,
) -> Option<Rect> {
    let thumb = layout::scrollbar_thumb(track, scroll_y, track.height(), content_h)?;
    let color = if hovered {
        theme.scrollbar_thumb_hover
    } else {
        theme.scrollbar_thumb
    };
    canvas.round_rect(thumb, thumb.width() / 2.0, with_opacity(color, alpha));
    Some(thumb)
}

pub fn draw_checkbox(
    canvas: &mut Canvas,
    theme: &Theme,
    rect: Rect,
    checked: bool,
    state: WidgetState,
) {
    let size = rect.width().min(rect.height()).min(18.0);
    let left = rect.left + (rect.width() - size) / 2.0;
    let top = rect.top + (rect.height() - size) / 2.0;
    let box_rect = Rect::new(left, top, left + size, top + size);
    let background = if checked {
        if state.hovered {
            theme.settings_primary_btn_hover
        } else {
            theme.settings_primary_btn
        }
    } else if state.hovered {
        theme.settings_control_hover
    } else {
        theme.settings_control_bg
    };
    canvas.round_rect(box_rect, 5.0, enabled_color(background, state));
    if checked {
        canvas.glyph(
            Glyph::Check,
            box_rect.inset(3.0),
            enabled_color(theme.settings_primary_text, state),
            1.7,
        );
    } else {
        canvas.stroke_round_rect(
            box_rect.inset(0.5),
            5.0,
            1.0,
            enabled_color(theme.settings_control_border, state),
        );
    }
    focus_ring(canvas, theme, box_rect, 5.0, state);
}

pub fn draw_nav(
    canvas: &mut Canvas,
    theme: &Theme,
    rect: Rect,
    label: &str,
    glyph: Glyph,
    selected: bool,
    state: WidgetState,
) {
    let fill = if selected {
        theme.settings_nav_active
    } else if state.hovered && !state.disabled {
        theme.settings_nav_hover
    } else {
        [0.0; 4]
    };
    canvas.round_rect(rect, 8.0, enabled_color(fill, state));
    let foreground = enabled_color(if selected { theme.accent } else { theme.muted }, state);
    let top = rect.top + (rect.height() - 18.0) / 2.0;
    canvas.glyph(
        glyph,
        Rect::new(rect.left + 14.0, top, rect.left + 32.0, top + 18.0),
        foreground,
        1.5,
    );
    canvas.text_styled(
        label,
        Rect::new(rect.left + 44.0, rect.top, rect.right - 12.0, rect.bottom),
        label_style(14.0, TextAlign::Left),
        foreground,
    );
    focus_ring(canvas, theme, rect, 8.0, state);
}

fn label_style(size: f32, align: TextAlign) -> TextStyle {
    TextStyle {
        size,
        weight: FontWeight::Medium,
        align,
        valign: VAlign::Center,
        ..TextStyle::default()
    }
}

fn enabled_color(color: Color, state: WidgetState) -> Color {
    with_opacity(color, if state.disabled { 0.4 } else { 1.0 })
}

fn with_opacity(mut color: Color, scale: f32) -> Color {
    let scale = if scale.is_finite() {
        scale.max(0.0)
    } else {
        0.0
    };
    color[3] = (color[3] * scale).clamp(0.0, 1.0);
    color
}

fn focus_ring(canvas: &mut Canvas, theme: &Theme, rect: Rect, radius: f32, state: WidgetState) {
    if state.focused && !state.disabled {
        let ring = Rect::new(
            rect.left - 2.0,
            rect.top - 2.0,
            rect.right + 2.0,
            rect.bottom + 2.0,
        );
        canvas.stroke_round_rect(ring, radius + 2.0, 1.5, theme.accent_border);
    }
}
