use super::*;
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

const TITLE_EDIT: u32 = 31001;
const DATE_EDIT: u32 = 31002;
const SAVE_COMMAND: u32 = 31003;
const CANCEL_COMMAND: u32 = 31004;
const HEADER_H: f32 = 46.0;
const TITLE_SIZE: f32 = 13.0;
const TITLE_FRAME_MIN_H: f32 = 40.0;
const TITLE_FRAME_MAX_H: f32 = 220.0;
const TITLE_FRAME_PAD: f32 = 16.0;
const EDITOR_W: f32 = 320.0;
const PICKER_GAP: f32 = 8.0;
const PICKER_H: f32 = 236.0;
const PICKER_MIN_H: f32 = 176.0;
const PICKER_MIN_YEAR: i32 = 1901;
const PICKER_MAX_YEAR: i32 = 2100;

thread_local! {
    // Countdown inputs must not affect the memo's independent IME/save lifecycle.
    static COUNTDOWN_IME: Cell<bool> = const { Cell::new(false) };
    static COUNTDOWN_IME_GUARD: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum CountdownAction {
    ToggleExpand,
    OpenNew,
    EditEvent(i64),
    DeleteEvent(i64),
    EditorSave,
    EditorCancel,
    EditorFocus(u32),
    ToggleDatePicker,
    PickerStepMonth(i32),
    PickDate(NaiveDate),
    PickToday,
}

#[derive(Default)]
pub(super) struct CountdownUi {
    pub(super) expanded: bool,
    pub(super) events: Vec<CountdownEvent>,
    scroll_y: f32,
    scroll_max: f32,
    editor: Option<CountdownEditor>,
    laying_out_editor: bool,
}

struct CountdownEditor {
    event: Option<CountdownEvent>,
    title: String,
    date: String,
    error: Option<String>,
    title_frame_h: f32,
    picker_open: bool,
    picker_year: i32,
    picker_month: u32,
    picker_h: f32,
    wheel_remainder: f32,
    loading: bool,
}

#[derive(Clone, Copy)]
struct CountdownEditorLayout {
    title_frame: R,
    date_label: R,
    date_frame: R,
    date_edit: R,
    date_edit_hit: R,
    date_picker_btn: R,
    picker_box: Option<R>,
    error: R,
    cancel: R,
    save: R,
    total_height: f32,
}

impl CountdownEditorLayout {
    fn new(w: f32, title_frame_h: f32, picker_h: Option<f32>) -> Self {
        let right = (w - 20.0).max(21.0);
        let title_bottom = 70.0 + title_frame_h;
        let date_frame = rect(20.0, title_bottom + 28.0, right, title_bottom + 60.0);
        let date_picker_btn = rect(
            (date_frame.right - 30.0).max(date_frame.left + 1.0),
            date_frame.top + 2.0,
            date_frame.right - 2.0,
            date_frame.bottom - 2.0,
        );
        let picker_box = picker_h.map(|h| {
            rect(
                20.0,
                date_frame.bottom + PICKER_GAP,
                right,
                date_frame.bottom + PICKER_GAP + h,
            )
        });
        let after_date = picker_box.map_or(date_frame.bottom, |r| r.bottom);
        Self {
            title_frame: rect(20.0, 70.0, right, title_bottom),
            date_label: rect(20.0, title_bottom + 10.0, right, title_bottom + 26.0),
            date_frame,
            date_edit: rect(
                date_frame.left + 8.0,
                date_frame.top + 6.0,
                (date_picker_btn.left - 4.0).max(date_frame.left + 9.0),
                date_frame.bottom - 6.0,
            ),
            date_edit_hit: rect(
                date_frame.left,
                date_frame.top,
                date_picker_btn.left,
                date_frame.bottom,
            ),
            date_picker_btn,
            picker_box,
            error: rect(20.0, after_date + 3.0, right, after_date + 19.0),
            cancel: rect(
                right - 148.0,
                after_date + 22.0,
                right - 78.0,
                after_date + 52.0,
            ),
            save: rect(right - 70.0, after_date + 22.0, right, after_date + 52.0),
            total_height: after_date + 60.0,
        }
    }
}

struct CountdownDatePickerLayout {
    prev_year: R,
    prev_month: R,
    header_title: R,
    next_month: R,
    next_year: R,
    weekday_row: R,
    grid: R,
    divider_y: f32,
    today_btn: R,
    today_hint: R,
}

impl CountdownDatePickerLayout {
    fn new(panel: R) -> Self {
        let compact = panel.height().max(PICKER_MIN_H) < 216.0;
        let inner_left = panel.left + 8.0;
        let inner_right = panel.right - 8.0;
        let pad_top = if compact { 5.0 } else { 8.0 };
        let pad_bottom = if compact { 4.0 } else { 5.0 };
        let header_h = if compact { 22.0 } else { 26.0 };
        let weekday_h = if compact { 16.0 } else { 18.0 };
        let footer_h = if compact { 20.0 } else { 22.0 };
        let gap1 = if compact { 2.0 } else { 4.0 };
        let gap2 = if compact { 1.0 } else { 2.0 };
        let gap3 = if compact { 3.0 } else { 4.0 };
        let gap4 = if compact { 2.0 } else { 3.0 };
        let header_top = panel.top + pad_top;
        let header_bottom = header_top + header_h;
        let weekday_row = rect(
            inner_left,
            header_bottom + gap1,
            inner_right,
            header_bottom + gap1 + weekday_h,
        );
        let grid_top = weekday_row.bottom + gap2;
        let grid_bottom = (panel.bottom - pad_bottom - footer_h - gap4 - gap3).max(grid_top + 6.0);
        let divider_y = grid_bottom + gap3;
        Self {
            prev_year: rect(inner_left, header_top, inner_left + 24.0, header_bottom),
            prev_month: rect(
                inner_left + 26.0,
                header_top,
                inner_left + 50.0,
                header_bottom,
            ),
            header_title: rect(
                inner_left + 52.0,
                header_top,
                inner_right - 52.0,
                header_bottom,
            ),
            next_month: rect(
                inner_right - 50.0,
                header_top,
                inner_right - 26.0,
                header_bottom,
            ),
            next_year: rect(inner_right - 24.0, header_top, inner_right, header_bottom),
            weekday_row,
            grid: rect(inner_left, grid_top, inner_right, grid_bottom),
            divider_y,
            today_btn: rect(
                inner_right - 48.0,
                divider_y + gap4,
                inner_right,
                panel.bottom - pad_bottom,
            ),
            today_hint: rect(
                inner_left + 2.0,
                divider_y + gap4,
                inner_right - 56.0,
                panel.bottom - pad_bottom,
            ),
        }
    }

    fn cell_rect(&self, index: usize) -> R {
        let cell_w = self.grid.width() / 7.0;
        let cell_h = self.grid.height() / 6.0;
        let left = self.grid.left + (index % 7) as f32 * cell_w;
        let top = self.grid.top + (index / 7) as f32 * cell_h;
        rect(left, top, left + cell_w, top + cell_h)
    }
}

/// Upcoming events (including today) precede past events. Equal-date rows have
/// deterministic user order even when the database supplies a different order.
pub(super) fn sorted_countdown_events(
    events: &[CountdownEvent],
    today: NaiveDate,
) -> Vec<CountdownEvent> {
    let mut sorted = events.to_vec();
    sorted.sort_by(|a, b| {
        let a_past = a.target_date < today;
        let b_past = b.target_date < today;
        a_past
            .cmp(&b_past)
            .then_with(|| {
                if a_past {
                    b.target_date.cmp(&a.target_date)
                } else {
                    a.target_date.cmp(&b.target_date)
                }
            })
            .then_with(|| a.sort_order.cmp(&b.sort_order))
            .then_with(|| a.id.cmp(&b.id))
    });
    sorted
}

pub(super) fn countdown_badge_text(target: NaiveDate, today: NaiveDate) -> String {
    match (target - today).num_days() {
        0 => "今天".to_owned(),
        days if days > 0 => format!("还有 {days} 天"),
        days => format!("已过去 {} 天", -days),
    }
}

fn title_style() -> TextStyle {
    TextStyle {
        size: TITLE_SIZE,
        weight: FontWeight::Medium,
        wrap: true,
        ..Default::default()
    }
}

/// Includes title, date subtitle, and vertical breathing room; never truncate a
/// long title to a fixed two-line row. The list viewport, not the row, clips it.
fn countdown_row_height(title: &str, title_width: f32) -> f32 {
    let measured =
        deskweave_render::measure_wrapped_text_height(title, title_width.max(1.0), title_style());
    countdown_row_height_from_title(measured)
}

fn countdown_row_height_from_title(title_h: f32) -> f32 {
    let title_h = if title_h.is_finite() {
        title_h.max(18.0)
    } else {
        18.0
    };
    (title_h.ceil() + 36.0).max(64.0)
}

fn editor_title_frame_height_from_content(content_h: f32) -> f32 {
    let content_h = if content_h.is_finite() {
        content_h.max(0.0)
    } else {
        0.0
    };
    (content_h.ceil() + TITLE_FRAME_PAD).clamp(TITLE_FRAME_MIN_H, TITLE_FRAME_MAX_H)
}

fn editor_title_frame_height(title: &str, edit_width: f32) -> f32 {
    if title.is_empty() {
        return editor_title_frame_height_from_content(0.0);
    }
    let measured = deskweave_render::measure_wrapped_text_height(
        title,
        edit_width.max(1.0),
        TextStyle {
            size: TITLE_SIZE,
            wrap: true,
            ..Default::default()
        },
    );
    editor_title_frame_height_from_content(measured)
}

fn countdown_intersection(a: R, b: R) -> Option<R> {
    let r = rect(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    );
    (r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

fn parse_countdown_date(value: &str) -> Option<NaiveDate> {
    let trimmed = value.trim();
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return None;
    }
    let (year, month, day) = if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        (&trimmed[..4], &trimmed[4..6], &trimmed[6..])
    } else {
        let separator = trimmed.chars().find(|ch| matches!(ch, '-' | '/' | '.'))?;
        let mut parts = trimmed.split(separator);
        let components = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        components
    };
    if year.len() != 4
        || !(1..=2).contains(&month.len())
        || !(1..=2).contains(&day.len())
        || ![year, month, day]
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let year: i32 = year.parse().ok()?;
    if year < 1 {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month.parse().ok()?, day.parse().ok()?)
}

fn step_picker_month(year: i32, month: u32, delta_months: i32) -> (i32, u32) {
    let min = PICKER_MIN_YEAR * 12;
    let max = PICKER_MAX_YEAR * 12 + 11;
    let current =
        year.clamp(PICKER_MIN_YEAR, PICKER_MAX_YEAR) * 12 + (month.clamp(1, 12) as i32 - 1);
    let next = current.saturating_add(delta_months).clamp(min, max);
    (next / 12, (next % 12 + 1) as u32)
}

fn resolve_editor_heights(raw_title_h: f32, picker_open: bool, max_h: f32) -> (f32, Option<f32>) {
    let raw_title_h = raw_title_h.clamp(TITLE_FRAME_MIN_H, TITLE_FRAME_MAX_H);
    if !picker_open {
        let max_title_h = (max_h - 190.0).clamp(TITLE_FRAME_MIN_H, TITLE_FRAME_MAX_H);
        return (raw_title_h.min(max_title_h), None);
    }
    let budget = (max_h - 190.0 - PICKER_GAP).max(TITLE_FRAME_MIN_H + PICKER_MIN_H);
    if raw_title_h + PICKER_H <= budget {
        (raw_title_h, Some(PICKER_H))
    } else if TITLE_FRAME_MIN_H + PICKER_H <= budget {
        (
            (budget - PICKER_H).clamp(TITLE_FRAME_MIN_H, raw_title_h),
            Some(PICKER_H),
        )
    } else {
        (
            TITLE_FRAME_MIN_H,
            Some((budget - TITLE_FRAME_MIN_H).clamp(PICKER_MIN_H, PICKER_H)),
        )
    }
}

fn countdown_composing() -> bool {
    COUNTDOWN_IME.with(Cell::get)
}

fn countdown_confirming_ime() -> bool {
    COUNTDOWN_IME_GUARD.with(|guard| {
        guard
            .get()
            .is_some_and(|time| time.elapsed().as_millis() < 100)
    })
}

impl App {
    pub(super) fn draw_countdown(
        &mut self,
        c: &mut Canvas,
        i: usize,
        w: f32,
        h: f32,
    ) -> Result<()> {
        let theme = self.theme();
        self.draw_frosted(c, self.panes[i].hwnd, w, h);
        let pad = layout::CARD_SHADOW_PAD;
        let card = rect(pad, pad, (w - pad).max(pad), (h - pad).max(pad));
        let left = card.left + 16.0;
        let right = (card.right - 16.0).max(left + 1.0);
        let header = rect(
            card.left + 5.0,
            card.top + 4.0,
            card.right - 5.0,
            card.top + HEADER_H - 4.0,
        );
        let expand = CountdownAction::ToggleExpand;
        let plus = CountdownAction::OpenNew;
        let chevron = rect(right - 24.0, card.top + 9.0, right + 4.0, card.top + 37.0);
        let plus_r = rect(right - 56.0, card.top + 9.0, right - 28.0, card.top + 37.0);
        let title_right = if self.countdown_ui.expanded {
            plus_r.left - 8.0
        } else {
            chevron.left - 8.0
        };
        if self.countdown_state(i, &expand).hovered {
            c.round_rect(header, 7.0, theme.hover_fill);
        }
        c.text_styled(
            "倒计时",
            rect(
                left,
                card.top + 9.0,
                (left + 65.0).min(title_right),
                card.top + 37.0,
            ),
            TextStyle {
                size: 15.0,
                weight: FontWeight::SemiBold,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.ink,
        );
        c.text_styled(
            &self.countdown_ui.events.len().to_string(),
            rect(left + 69.0, card.top + 10.0, title_right, card.top + 36.0),
            TextStyle {
                size: 11.0,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.dimmed,
        );
        if self.countdown_ui.expanded {
            widgets::draw_button(
                c,
                &theme,
                plus_r,
                "",
                Some(Glyph::Plus),
                ButtonKind::Ghost,
                self.countdown_state(i, &plus),
            );
            self.countdown_hit(i, plus_r, plus);
        }
        widgets::draw_button(
            c,
            &theme,
            chevron,
            "",
            Some(if self.countdown_ui.expanded {
                Glyph::ChevronUp
            } else {
                Glyph::ChevronDown
            }),
            ButtonKind::Ghost,
            self.countdown_state(i, &expand),
        );
        // Exclude the plus button from the broad expand target.
        self.countdown_hit(
            i,
            rect(header.left, header.top, title_right + 4.0, header.bottom),
            expand.clone(),
        );
        self.countdown_hit(i, chevron, expand);
        if !self.countdown_ui.expanded {
            self.countdown_ui.scroll_y = 0.0;
            self.countdown_ui.scroll_max = 0.0;
            return Ok(());
        }
        c.fill_rect(
            rect(left, card.top + HEADER_H, right, card.top + HEADER_H + 1.0),
            theme.divider,
        );
        let viewport = rect(
            left - 7.0,
            card.top + HEADER_H + 7.0,
            right + 7.0,
            (card.bottom - 10.0).max(card.top + HEADER_H + 8.0),
        );
        let today = Local::now().date_naive();
        let events = sorted_countdown_events(&self.countdown_ui.events, today);
        // Reserve the same badge column for every row, including on hover. This
        // keeps wrapping and scroll offsets stable when edit/delete appear.
        let badge_w = 112.0_f32.min((viewport.width() - 68.0).max(58.0));
        let title_width = (viewport.width() - badge_w - 28.0).max(1.0);
        let heights: Vec<_> = events
            .iter()
            .map(|event| countdown_row_height(&event.title, title_width))
            .collect();
        let content_h = heights.iter().sum::<f32>();
        self.countdown_ui.scroll_max = (content_h - viewport.height()).max(0.0);
        self.countdown_ui.scroll_y = self
            .countdown_ui
            .scroll_y
            .clamp(0.0, self.countdown_ui.scroll_max);
        c.push_clip(viewport);
        if events.is_empty() {
            c.text_styled(
                "还没有倒计时\n点击右上角 + 添加重要日子",
                viewport.inset(10.0),
                TextStyle {
                    size: 12.0,
                    wrap: true,
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                theme.dimmed,
            );
        }
        let mut y = viewport.top - self.countdown_ui.scroll_y;
        for (event, row_h) in events.iter().zip(heights) {
            let row = rect(viewport.left, y, viewport.right, y + row_h);
            y += row_h;
            if row.bottom <= viewport.top || row.top >= viewport.bottom {
                continue;
            }
            let edit = CountdownAction::EditEvent(event.id);
            let delete = CountdownAction::DeleteEvent(event.id);
            let hovered = contains(row, self.panes[i].mouse.0, self.panes[i].mouse.1)
                && contains(viewport, self.panes[i].mouse.0, self.panes[i].mouse.1);
            if hovered {
                c.round_rect(row.inset(1.0), 7.0, theme.hover_fill);
            }
            let past = event.target_date < today;
            let text_top = row.top + 8.0;
            let title_h = row_h - 36.0;
            c.text_styled(
                &event.title,
                rect(
                    row.left + 8.0,
                    text_top,
                    row.left + 8.0 + title_width,
                    text_top + title_h,
                ),
                title_style(),
                if past { theme.dimmed } else { theme.ink },
            );
            let badge = rect(
                row.right - badge_w - 8.0,
                row.top + 8.0,
                row.right - 8.0,
                row.top + 32.0,
            );
            c.round_rect(
                badge,
                5.0,
                if past {
                    theme.pill_track
                } else {
                    theme.accent_soft
                },
            );
            c.text_styled(
                &countdown_badge_text(event.target_date, today),
                badge.inset(2.0),
                TextStyle {
                    size: 11.0,
                    weight: FontWeight::SemiBold,
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                if past { theme.dimmed } else { theme.accent },
            );
            c.text_styled(
                &event.target_date.to_string(),
                rect(
                    row.left + 8.0,
                    row.bottom - 23.0,
                    row.right - 70.0,
                    row.bottom - 6.0,
                ),
                TextStyle {
                    size: 10.0,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                if past {
                    alpha(theme.dimmed, 0.82)
                } else {
                    theme.muted
                },
            );
            let edit_r = rect(
                row.right - 58.0,
                row.bottom - 29.0,
                row.right - 32.0,
                row.bottom - 3.0,
            );
            let delete_r = rect(
                row.right - 30.0,
                row.bottom - 29.0,
                row.right - 4.0,
                row.bottom - 3.0,
            );
            if hovered
                || self.countdown_state(i, &edit).focused
                || self.countdown_state(i, &delete).focused
            {
                for (r, glyph, action) in [
                    (edit_r, Glyph::Pencil, edit.clone()),
                    (delete_r, Glyph::Trash, delete.clone()),
                ] {
                    widgets::draw_button(
                        c,
                        &theme,
                        r,
                        "",
                        Some(glyph),
                        ButtonKind::Ghost,
                        self.countdown_state(i, &action),
                    );
                }
            }
            // Precise clipped targets prevent invisible offscreen rows responding.
            for (r, action) in [(edit_r, edit), (delete_r, delete)] {
                if let Some(hit) = countdown_intersection(r, viewport) {
                    self.countdown_hit(i, hit, action);
                }
            }
        }
        c.pop_clip();
        if self.countdown_ui.scroll_max > 0.0 {
            let hovered = self.panes[i].mouse.0 >= viewport.right - 4.0
                && contains(viewport, self.panes[i].mouse.0, self.panes[i].mouse.1);
            widgets::draw_scrollbar(
                c,
                &theme,
                rect(
                    viewport.right + 1.0,
                    viewport.top,
                    viewport.right + 4.0,
                    viewport.bottom,
                ),
                content_h,
                self.countdown_ui.scroll_y,
                hovered,
                if hovered { 1.0 } else { 0.65 },
            );
        }
        Ok(())
    }

    fn countdown_state(&self, i: usize, action: &CountdownAction) -> WidgetState {
        let action = Action::Countdown(action.clone());
        WidgetState {
            hovered: self.panes[i].hovered.as_ref() == Some(&action),
            focused: self.panes[i].focused.as_ref() == Some(&action),
            ..Default::default()
        }
    }

    fn countdown_hit(&mut self, i: usize, r: R, action: CountdownAction) {
        if r.width() > 0.0 && r.height() > 0.0 {
            self.panes[i].hits.push(Hit {
                rect: r,
                action: Action::Countdown(action),
            });
        }
    }

    pub(super) fn countdown_action(&mut self, action: CountdownAction) -> Result<()> {
        match action {
            CountdownAction::ToggleExpand => {
                self.countdown_ui.expanded = !self.countdown_ui.expanded;
                self.update_calendar_layout()?;
            }
            CountdownAction::OpenNew => self.open_countdown_editor(None)?,
            CountdownAction::EditEvent(id) => {
                if let Some(event) = self
                    .countdown_ui
                    .events
                    .iter()
                    .find(|event| event.id == id)
                    .cloned()
                {
                    self.open_countdown_editor(Some(event))?;
                }
            }
            CountdownAction::DeleteEvent(id) => {
                self.store.delete_countdown(id).context("删除倒计时失败")?;
                self.countdown_ui.events = self
                    .store
                    .countdown_events()
                    .context("重新读取倒计时失败")?;
                if self
                    .countdown_ui
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.event.as_ref())
                    .is_some_and(|event| event.id == id)
                {
                    self.close_countdown_editor();
                }
                self.countdown_ui.scroll_y =
                    self.countdown_ui.scroll_y.min(self.countdown_ui.scroll_max);
                self.update_calendar_layout()?;
            }
            CountdownAction::EditorSave => self.save_countdown_editor()?,
            CountdownAction::EditorCancel => {
                if !countdown_composing() && !countdown_confirming_ime() {
                    self.close_countdown_editor();
                }
            }
            CountdownAction::ToggleDatePicker => {
                let live_date = self.controls.get(&DATE_EDIT).copied().map(text);
                if let Some(editor) = self.countdown_ui.editor.as_mut() {
                    editor.picker_open = !editor.picker_open;
                    editor.wheel_remainder = 0.0;
                    if editor.picker_open {
                        if let Some(value) = live_date {
                            editor.date = value;
                        }
                        let date = parse_countdown_date(&editor.date)
                            .unwrap_or_else(|| Local::now().date_naive());
                        editor.picker_year = date.year().clamp(PICKER_MIN_YEAR, PICKER_MAX_YEAR);
                        editor.picker_month = date.month();
                    }
                }
                self.layout_countdown_editor()?;
            }
            CountdownAction::PickerStepMonth(delta) => {
                if let Some(editor) = self.countdown_ui.editor.as_mut() {
                    (editor.picker_year, editor.picker_month) =
                        step_picker_month(editor.picker_year, editor.picker_month, delta);
                }
            }
            CountdownAction::PickDate(date) => self.apply_picked_countdown_date(date)?,
            CountdownAction::PickToday => {
                self.apply_picked_countdown_date(Local::now().date_naive())?;
            }
            CountdownAction::EditorFocus(id) => {
                if let Some(edit) = self
                    .controls
                    .get(&id)
                    .copied()
                    .filter(|_| id == TITLE_EDIT || id == DATE_EDIT)
                {
                    unsafe {
                        let _ = SetFocus(Some(edit));
                    }
                }
            }
        }
        self.invalidate_countdown();
        Ok(())
    }

    fn invalidate_countdown(&self) {
        for kind in [COUNTDOWN, COUNTDOWN_EDITOR] {
            if let Some(hwnd) = self.window(kind) {
                self.invalidate_hwnd(hwnd);
            }
        }
    }

    pub(super) fn countdown_wheel(&mut self, delta: f32) -> Result<()> {
        if self.countdown_ui.expanded && delta.is_finite() {
            self.countdown_ui.scroll_y = (self.countdown_ui.scroll_y - delta / 120.0 * 54.0)
                .clamp(0.0, self.countdown_ui.scroll_max);
            if let Some(hwnd) = self.window(COUNTDOWN) {
                self.invalidate_hwnd(hwnd);
            }
        }
        Ok(())
    }

    pub(super) fn countdown_editor_wheel(&mut self, delta: f32) -> Result<()> {
        if !delta.is_finite() {
            return Ok(());
        }
        let Some(editor) = self.countdown_ui.editor.as_mut() else {
            return Ok(());
        };
        if !editor.picker_open {
            return Ok(());
        }
        editor.wheel_remainder += delta;
        while editor.wheel_remainder.abs() >= 120.0 {
            let previous = editor.wheel_remainder > 0.0;
            editor.wheel_remainder -= if previous { 120.0 } else { -120.0 };
            (editor.picker_year, editor.picker_month) = step_picker_month(
                editor.picker_year,
                editor.picker_month,
                if previous { -1 } else { 1 },
            );
        }
        self.invalidate_countdown();
        Ok(())
    }

    fn apply_picked_countdown_date(&mut self, date: NaiveDate) -> Result<()> {
        let formatted = date.to_string();
        let Some(editor) = self.countdown_ui.editor.as_mut() else {
            return Ok(());
        };
        editor.date = formatted.clone();
        editor.picker_year = date.year().clamp(PICKER_MIN_YEAR, PICKER_MAX_YEAR);
        editor.picker_month = date.month();
        editor.picker_open = false;
        editor.wheel_remainder = 0.0;
        editor.error = None;
        // SetWindowText sends EN_CHANGE synchronously; keep the draft update atomic.
        editor.loading = true;
        let edit = self.controls.get(&DATE_EDIT).copied();
        if let Some(edit) = edit {
            set_text(edit, &formatted);
        }
        if let Some(editor) = self.countdown_ui.editor.as_mut() {
            editor.loading = false;
        }
        self.layout_countdown_editor()?;
        if let Some(edit) = edit {
            let end = formatted.encode_utf16().count();
            unsafe {
                let _ = SetFocus(Some(edit));
                SendMessageW(
                    edit,
                    EM_SETSEL,
                    Some(WPARAM(end)),
                    Some(LPARAM(end as isize)),
                );
            }
        }
        Ok(())
    }

    fn open_countdown_editor(&mut self, event: Option<CountdownEvent>) -> Result<()> {
        // Keep an existing unsaved draft intact when the user clicks + again.
        if let Some(hwnd) = self.window(COUNTDOWN_EDITOR) {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetForegroundWindow(hwnd);
            }
            return Ok(());
        }
        COUNTDOWN_IME.with(|ime| ime.set(false));
        COUNTDOWN_IME_GUARD.with(|guard| guard.set(None));
        let title = event
            .as_ref()
            .map(|event| event.title.clone())
            .unwrap_or_default();
        let initial_date = event
            .as_ref()
            .map(|event| event.target_date)
            .unwrap_or_else(|| Local::now().date_naive());
        let date = initial_date.to_string();
        let title_frame_h = editor_title_frame_height(&title, EDITOR_W - 56.0);
        self.countdown_ui.editor = Some(CountdownEditor {
            event,
            title,
            date,
            error: None,
            title_frame_h,
            picker_open: false,
            picker_year: initial_date.year().clamp(PICKER_MIN_YEAR, PICKER_MAX_YEAR),
            picker_month: initial_date.month(),
            picker_h: PICKER_H,
            wheel_remainder: 0.0,
            loading: true,
        });
        let target = self.countdown_editor_target_rect(190.0 + title_frame_h)?;
        let hwnd = match self.new_pane(COUNTDOWN_EDITOR, "倒计时", target, false) {
            Ok(hwnd) => hwnd,
            Err(error) => {
                self.countdown_ui.editor = None;
                return Err(error);
            }
        };
        set_window_dark_titlebar(hwnd, self.theme().is_dark);
        set_window_rounded_corners(hwnd, true);
        let built = (|| -> Result<()> {
            let editor = self.countdown_ui.editor.as_ref().unwrap();
            let initial_title = editor.title.clone();
            let initial_date = editor.date.clone();
            for (id, initial, cue) in [
                (TITLE_EDIT, initial_title, "写下重要的日子…"),
                (DATE_EDIT, initial_date, "YYYY-MM-DD"),
            ] {
                let edit = if id == TITLE_EDIT {
                    borderless_multiline_edit(
                        hwnd,
                        &initial,
                        id,
                        (0, 0, 1, 1),
                        false,
                        self.dpi,
                        TITLE_SIZE,
                    )
                } else {
                    borderless_edit(
                        hwnd,
                        &initial,
                        id,
                        (0, 0, 1, 1),
                        false,
                        self.dpi,
                        TITLE_SIZE,
                    )
                };
                if edit.is_invalid() {
                    return Err(anyhow!("创建倒计时输入框失败"));
                }
                unsafe {
                    if !SetWindowSubclass(
                        edit,
                        Some(countdown_edit_subclass),
                        id as usize,
                        hwnd.0 as usize,
                    )
                    .as_bool()
                    {
                        let _ = DestroyWindow(edit);
                        return Err(anyhow!("初始化倒计时输入框失败"));
                    }
                    // Allow complete 500-scalar drafts (including surrogate pairs)
                    // and report the true scalar limit on Save, rather than truncate.
                    SendMessageW(
                        edit,
                        EM_SETLIMITTEXT,
                        Some(WPARAM(if id == TITLE_EDIT { 2048 } else { 32 })),
                        Some(LPARAM(0)),
                    );
                }
                set_edit_cue(edit, cue);
                self.controls.insert(id, edit);
            }
            Ok(())
        })();
        if let Err(error) = built {
            self.close_countdown_editor();
            return Err(error);
        }
        if let Some(editor) = self.countdown_ui.editor.as_mut() {
            editor.loading = false;
        }
        self.layout_countdown_editor()?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(hwnd);
        }
        if let Some(edit) = self.controls.get(&TITLE_EDIT) {
            unsafe {
                let _ = SetFocus(Some(*edit));
                SendMessageW(*edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
        }
        self.invalidate_countdown();
        Ok(())
    }

    fn countdown_editor_target_rect(&self, height: f32) -> Result<host::Rect> {
        let scale = self.dpi;
        let work = self.monitor.work_rect;
        let width = (EDITOR_W * scale).round() as i32;
        let max_h =
            (work.height() as f32 / scale - 16.0).max(190.0 + 40.0 + PICKER_GAP + PICKER_MIN_H);
        let height = (height.clamp(230.0, max_h) * scale).round() as i32;
        let mut anchor = RECT {
            left: work.left,
            top: work.top + 24,
            right: work.left + 320,
            bottom: work.top + 70,
        };
        if let Some(hwnd) = self.window(COUNTDOWN).or_else(|| self.window(CAL)) {
            unsafe {
                GetWindowRect(hwnd, &mut anchor)?;
            }
        }
        let gap = (10.0 * scale).round() as i32;
        let mut left = anchor.right + gap;
        if left + width > work.right {
            left = anchor.left - gap - width;
        }
        left = left.clamp(work.left, (work.right - width).max(work.left));
        let top = anchor
            .top
            .clamp(work.top, (work.bottom - height).max(work.top));
        Ok(host::Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        })
    }

    pub(super) fn draw_countdown_editor(
        &mut self,
        c: &mut Canvas,
        i: usize,
        w: f32,
        h: f32,
    ) -> Result<()> {
        let Some(editor) = self.countdown_ui.editor.as_ref() else {
            return Ok(());
        };
        let theme = self.theme();
        self.draw_frosted_full(c, self.panes[i].hwnd, w, h);
        let picker_open = editor.picker_open;
        let picker_year = editor.picker_year;
        let picker_month = editor.picker_month;
        let selected_date = parse_countdown_date(&editor.date);
        let fields = CountdownEditorLayout::new(
            w,
            editor.title_frame_h,
            picker_open.then_some(editor.picker_h),
        );
        c.push_clip(rect(0.0, 0.0, w, h));
        c.text_styled(
            if editor.event.is_some() {
                "编辑倒计时"
            } else {
                "新建倒计时"
            },
            rect(20.0, 13.0, w - 52.0, 43.0),
            TextStyle {
                size: 18.0,
                weight: FontWeight::SemiBold,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.ink,
        );
        let close_r = rect(w - 45.0, 13.0, w - 17.0, 41.0);
        widgets::draw_button(
            c,
            &theme,
            close_r,
            "",
            Some(Glyph::Close),
            ButtonKind::Ghost,
            self.countdown_state(i, &CountdownAction::EditorCancel),
        );
        c.text_styled(
            "事项",
            rect(20.0, 50.0, w - 20.0, 67.0),
            TextStyle {
                size: 11.0,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.muted,
        );
        c.text_styled(
            "目标日期 · YYYY-MM-DD",
            fields.date_label,
            TextStyle {
                size: 11.0,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.muted,
        );
        for frame in [fields.title_frame, fields.date_frame] {
            c.round_rect(frame, 7.0, theme.settings_card_bg);
            c.stroke_round_rect(frame, 7.0, 1.0, theme.settings_control_border);
        }
        if let Some(error) = &editor.error {
            c.text_styled(
                error,
                fields.error,
                TextStyle {
                    size: 10.0,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                theme.settings_danger,
            );
        }
        let picker_action = CountdownAction::ToggleDatePicker;
        if picker_open {
            c.round_rect(fields.date_picker_btn, 6.0, theme.accent_soft);
            c.glyph(
                Glyph::Calendar,
                fields.date_picker_btn.inset(6.0),
                theme.accent,
                1.5,
            );
        } else {
            widgets::draw_button(
                c,
                &theme,
                fields.date_picker_btn,
                "",
                Some(Glyph::Calendar),
                ButtonKind::Ghost,
                self.countdown_state(i, &picker_action),
            );
        }
        self.countdown_hit(i, fields.date_picker_btn, picker_action);
        if let Some(picker_box) = fields.picker_box {
            self.draw_countdown_date_picker(
                c,
                i,
                picker_box,
                picker_year,
                picker_month,
                selected_date,
            )?;
        }
        for (r, label, action, kind) in [
            (
                fields.cancel,
                "取消",
                CountdownAction::EditorCancel,
                ButtonKind::Secondary,
            ),
            (
                fields.save,
                "保存",
                CountdownAction::EditorSave,
                ButtonKind::Primary,
            ),
        ] {
            widgets::draw_button(
                c,
                &theme,
                r,
                label,
                None,
                kind,
                self.countdown_state(i, &action),
            );
            self.countdown_hit(i, r, action);
        }
        self.countdown_hit(i, close_r, CountdownAction::EditorCancel);
        self.countdown_hit(
            i,
            fields.title_frame,
            CountdownAction::EditorFocus(TITLE_EDIT),
        );
        self.countdown_hit(
            i,
            fields.date_edit_hit,
            CountdownAction::EditorFocus(DATE_EDIT),
        );
        c.pop_clip();
        Ok(())
    }

    fn draw_countdown_date_picker(
        &mut self,
        c: &mut Canvas,
        i: usize,
        panel: R,
        year: i32,
        month: u32,
        selected_date: Option<NaiveDate>,
    ) -> Result<()> {
        let theme = self.theme();
        let fields = CountdownDatePickerLayout::new(panel);
        let compact = panel.height() < 216.0;
        c.round_rect(panel, 8.0, theme.settings_card_bg);
        c.stroke_round_rect(panel, 8.0, 1.0, theme.settings_control_border);
        for (r, label, glyph, delta, disabled) in [
            (fields.prev_year, "«", None, -12, year == PICKER_MIN_YEAR),
            (
                fields.prev_month,
                "",
                Some(Glyph::ChevronLeft),
                -1,
                year == PICKER_MIN_YEAR && month == 1,
            ),
            (
                fields.next_month,
                "",
                Some(Glyph::ChevronRight),
                1,
                year == PICKER_MAX_YEAR && month == 12,
            ),
            (fields.next_year, "»", None, 12, year == PICKER_MAX_YEAR),
        ] {
            let action = CountdownAction::PickerStepMonth(delta);
            let mut state = self.countdown_state(i, &action);
            state.disabled = disabled;
            widgets::draw_button(c, &theme, r, label, glyph, ButtonKind::Ghost, state);
            if !disabled {
                self.countdown_hit(i, r, action);
            }
        }
        c.text_styled(
            &format!("{year}年 {month}月"),
            fields.header_title,
            TextStyle {
                size: 12.0,
                weight: FontWeight::SemiBold,
                align: TextAlign::Center,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.ink,
        );
        let headers = if self.config.week_starts_monday {
            ["一", "二", "三", "四", "五", "六", "日"]
        } else {
            ["日", "一", "二", "三", "四", "五", "六"]
        };
        let cell_w = fields.weekday_row.width() / 7.0;
        for (column, name) in headers.into_iter().enumerate() {
            let x = fields.weekday_row.left + column as f32 * cell_w;
            c.text_styled(
                name,
                rect(
                    x,
                    fields.weekday_row.top,
                    x + cell_w,
                    fields.weekday_row.bottom,
                ),
                TextStyle {
                    size: 10.0,
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                if matches!(name, "六" | "日") {
                    theme.weekend_text
                } else {
                    theme.muted
                },
            );
        }
        let today = Local::now().date_naive();
        let dates = CalendarService::month_grid(year, month, self.config.week_starts_monday)?;
        for (position, date) in dates.into_iter().enumerate() {
            let cell = fields.cell_rect(position).inset(1.5);
            let action = CountdownAction::PickDate(date);
            let state = self.countdown_state(i, &action);
            let is_selected = selected_date == Some(date);
            let is_today = date == today;
            if is_selected {
                c.round_rect(cell, 4.0, theme.settings_primary_btn);
            } else if is_today {
                c.round_rect(cell, 4.0, theme.accent_soft);
                c.stroke_round_rect(cell, 4.0, 1.0, theme.accent);
            } else if state.hovered {
                c.round_rect(cell, 4.0, theme.hover_fill);
            }
            let color = if is_selected {
                theme.settings_primary_text
            } else if is_today {
                theme.accent
            } else if date.month() != month || date.year() != year {
                theme.dimmed
            } else if date.weekday().number_from_monday() >= 6 {
                theme.weekend_text
            } else {
                theme.ink
            };
            c.text_styled(
                &date.day().to_string(),
                cell,
                TextStyle {
                    size: if compact { 10.5 } else { 11.5 },
                    weight: if is_selected || is_today {
                        FontWeight::SemiBold
                    } else {
                        FontWeight::Regular
                    },
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                color,
            );
            self.countdown_hit(i, cell, action);
        }
        c.fill_rect(
            rect(
                fields.grid.left,
                fields.divider_y,
                fields.grid.right,
                fields.divider_y + 1.0,
            ),
            theme.divider,
        );
        c.text_styled(
            &format!("今天 {today}"),
            fields.today_hint,
            TextStyle {
                size: 10.5,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.muted,
        );
        let today_action = CountdownAction::PickToday;
        widgets::draw_button(
            c,
            &theme,
            fields.today_btn,
            "今天",
            None,
            ButtonKind::Ghost,
            self.countdown_state(i, &today_action),
        );
        self.countdown_hit(i, fields.today_btn, today_action);
        Ok(())
    }

    pub(super) fn layout_countdown_editor(&mut self) -> Result<()> {
        if self.countdown_ui.laying_out_editor {
            return Ok(());
        }
        let Some(hwnd) = self.window(COUNTDOWN_EDITOR) else {
            return Ok(());
        };
        let Some(editor) = self.countdown_ui.editor.as_ref() else {
            return Ok(());
        };
        let picker_open = editor.picker_open;
        let scale = self.dpi;
        let title_edit_w = (EDITOR_W - 56.0).max(1.0);
        let (draft, edit_measured) = if let Some(edit) = self.controls.get(&TITLE_EDIT).copied() {
            // Measure at the true, unscrolled width, not the initial 1x1 HWND size
            // or the narrower client area left by a previous overflow scrollbar.
            set_edit_vscroll(edit, false);
            let target_w = (title_edit_w * scale).round().max(1.0) as i32;
            let min_h = ((TITLE_FRAME_MIN_H - TITLE_FRAME_PAD) * scale)
                .round()
                .max(1.0) as i32;
            let current = client(edit);
            if current.right != target_w || current.bottom < min_h {
                unsafe {
                    SetWindowPos(
                        edit,
                        None,
                        0,
                        0,
                        target_w,
                        current.bottom.max(min_h),
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )?;
                }
            }
            let draft = text(edit);
            let measured = if draft.is_empty() {
                0.0
            } else {
                measure_edit_content_height(edit, scale)
            };
            (draft, measured)
        } else {
            (editor.title.clone(), 0.0)
        };
        let dw_measured = if draft.is_empty() {
            0.0
        } else {
            deskweave_render::measure_wrapped_text_height(
                &draft,
                title_edit_w,
                TextStyle {
                    size: TITLE_SIZE,
                    wrap: true,
                    ..Default::default()
                },
            )
        };
        let content_h = dw_measured.max(edit_measured);
        let raw_title_h = editor_title_frame_height_from_content(content_h);
        let max_h = (self.monitor.work_rect.height() as f32 / scale - 16.0).max(230.0);
        let (title_frame_h, picker_h) = resolve_editor_heights(raw_title_h, picker_open, max_h);
        let fields = CountdownEditorLayout::new(EDITOR_W, title_frame_h, picker_h);
        let title_edit_rect = fields.title_frame.inset(8.0);
        let title_overflow = content_h > title_edit_rect.height() + 1.0;
        let target = self.countdown_editor_target_rect(fields.total_height)?;
        self.countdown_ui.laying_out_editor = true;
        if let Some(editor) = self.countdown_ui.editor.as_mut() {
            editor.title_frame_h = title_frame_h;
            editor.picker_h = picker_h.unwrap_or(PICKER_H);
        }
        let result = (|| -> Result<()> {
            let mut current_window = RECT::default();
            unsafe {
                GetWindowRect(hwnd, &mut current_window)?;
            }
            let window_changed = current_window.left != target.left
                || current_window.top != target.top
                || current_window.right != target.right
                || current_window.bottom != target.bottom;
            if window_changed {
                self.reposition_pane(hwnd, target)?;
            }
            for (id, r) in [(TITLE_EDIT, title_edit_rect), (DATE_EDIT, fields.date_edit)] {
                if let Some(edit) = self.controls.get(&id).copied() {
                    if id == TITLE_EDIT {
                        set_edit_vscroll(edit, title_overflow);
                    }
                    let px = (r.left * scale).round() as i32;
                    let py = (r.top * scale).round() as i32;
                    let pw = (r.width() * scale).round().max(1.0) as i32;
                    let ph = (r.height() * scale).round().max(1.0) as i32;
                    unsafe {
                        let mut current_edit = RECT::default();
                        GetWindowRect(edit, &mut current_edit)?;
                        let mut origin = POINT {
                            x: current_edit.left,
                            y: current_edit.top,
                        };
                        let _ = ScreenToClient(hwnd, &mut origin);
                        let bounds_changed = origin.x != px
                            || origin.y != py
                            || current_edit.right - current_edit.left != pw
                            || current_edit.bottom - current_edit.top != ph;
                        SetWindowPos(edit, None, px, py, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE)?;
                        if id == TITLE_EDIT && !title_overflow {
                            sync_edit_scroll_top(edit);
                        }
                        let _ = ShowWindow(edit, SW_SHOWNOACTIVATE);
                        if bounds_changed || window_changed {
                            let _ = InvalidateRect(Some(edit), None, true);
                        }
                    }
                }
            }
            Ok(())
        })();
        self.countdown_ui.laying_out_editor = false;
        self.invalidate_hwnd(hwnd);
        result
    }

    pub(super) fn countdown_edit(&mut self, id: u32, notification: u32) -> Result<()> {
        match id {
            SAVE_COMMAND => return self.countdown_action(CountdownAction::EditorSave),
            CANCEL_COMMAND => {
                self.countdown_editor_escape()?;
                return Ok(());
            }
            TITLE_EDIT | DATE_EDIT => {}
            _ => return Ok(()),
        }
        if self
            .countdown_ui
            .editor
            .as_ref()
            .is_none_or(|editor| editor.loading)
        {
            return Ok(());
        }
        if notification == EN_CHANGE {
            if let Some(edit) = self.controls.get(&id).copied() {
                let value = text(edit);
                if let Some(editor) = self.countdown_ui.editor.as_mut() {
                    if id == TITLE_EDIT {
                        editor.title = value;
                    } else {
                        if let Some(parsed) = parse_countdown_date(&value) {
                            editor.picker_year =
                                parsed.year().clamp(PICKER_MIN_YEAR, PICKER_MAX_YEAR);
                            editor.picker_month = parsed.month();
                        }
                        editor.date = value;
                    }
                    editor.error = None;
                }
            }
            if id == TITLE_EDIT {
                self.layout_countdown_editor()?;
            }
        }
        self.invalidate_countdown();
        Ok(())
    }

    fn save_countdown_editor(&mut self) -> Result<()> {
        if countdown_composing() || countdown_confirming_ime() {
            return Ok(());
        }
        let Some(editor) = self.countdown_ui.editor.as_ref() else {
            return Ok(());
        };
        // Read live EDIT text even if EN_CHANGE was missed during an IME commit.
        let title = self
            .controls
            .get(&TITLE_EDIT)
            .copied()
            .map(text)
            .unwrap_or_else(|| editor.title.clone());
        let date_text = self
            .controls
            .get(&DATE_EDIT)
            .copied()
            .map(text)
            .unwrap_or_else(|| editor.date.clone());
        let title = title.trim().to_owned();
        let validation = if title.is_empty() {
            Some("请填写事项名称")
        } else if title.chars().count() > 500 {
            Some("事项名称不能超过 500 个字")
        } else if parse_countdown_date(&date_text).is_none() {
            Some("请输入有效日期（如 2026-12-31），或点右侧日历选择")
        } else {
            None
        };
        if let Some(error) = validation {
            if let Some(editor) = self.countdown_ui.editor.as_mut() {
                editor.error = Some(error.to_owned());
            }
            self.invalidate_countdown();
            return Ok(());
        }
        let date = parse_countdown_date(&date_text).unwrap();
        let event = editor.event.clone();
        let saved = if let Some(mut event) = event {
            event.title = title;
            event.target_date = date;
            self.store.update_countdown(&event).map(|_| event)
        } else {
            self.store.add_countdown(&title, date)
        };
        let saved_event = match saved {
            Ok(event) => event,
            Err(error) => {
                if let Some(editor) = self.countdown_ui.editor.as_mut() {
                    editor.error = Some("保存失败，内容已保留，请重试".to_owned());
                }
                self.invalidate_countdown();
                return Err(error.context("保存倒计时失败，已保留未保存内容"));
            }
        };
        // Preserve the new identity before reload: a retry after a transient
        // reload failure must update this record, never create a duplicate.
        if let Some(editor) = self.countdown_ui.editor.as_mut() {
            editor.event = Some(saved_event);
        }
        // Do not discard the draft if reloading fails after a successful write.
        match self.store.countdown_events() {
            Ok(events) => self.countdown_ui.events = events,
            Err(error) => {
                if let Some(editor) = self.countdown_ui.editor.as_mut() {
                    editor.error = Some("已保存，但刷新失败，请稍后重试".to_owned());
                }
                self.invalidate_countdown();
                return Err(error.context("倒计时已保存，但重新读取失败"));
            }
        }
        self.close_countdown_editor();
        self.update_calendar_layout()?;
        self.invalidate_countdown();
        Ok(())
    }

    pub(super) fn countdown_editor_escape(&mut self) -> Result<()> {
        if countdown_composing() || countdown_confirming_ime() {
            return Ok(());
        }
        if let Some(editor) = self.countdown_ui.editor.as_mut()
            && editor.picker_open
        {
            editor.picker_open = false;
            editor.wheel_remainder = 0.0;
            self.layout_countdown_editor()?;
            self.invalidate_countdown();
        } else {
            self.close_countdown_editor();
        }
        Ok(())
    }

    pub(super) fn close_countdown_editor(&mut self) {
        let hwnd = self.window(COUNTDOWN_EDITOR);
        self.countdown_ui.editor = None;
        self.countdown_ui.laying_out_editor = false;
        self.controls.remove(&TITLE_EDIT);
        self.controls.remove(&DATE_EDIT);
        COUNTDOWN_IME.with(|ime| ime.set(false));
        COUNTDOWN_IME_GUARD.with(|guard| guard.set(None));
        if let Some(hwnd) = hwnd {
            if let Some(i) = self.pane_index(hwnd) {
                self.panes.remove(i);
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        if let Some(hwnd) = self.window(COUNTDOWN) {
            self.invalidate_hwnd(hwnd);
        }
    }
}

unsafe extern "system" fn countdown_edit_subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    subclass_id: usize,
    editor_hwnd: usize,
) -> LRESULT {
    unsafe {
        let parent = HWND(editor_hwnd as *mut _);
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(countdown_edit_subclass), subclass_id);
        }
        if msg == WM_IME_STARTCOMPOSITION {
            COUNTDOWN_IME.with(|ime| ime.set(true));
        }
        if msg == WM_IME_ENDCOMPOSITION {
            let result = DefSubclassProc(hwnd, msg, w, l);
            COUNTDOWN_IME.with(|ime| ime.set(false));
            COUNTDOWN_IME_GUARD.with(|guard| guard.set(Some(Instant::now())));
            if subclass_id == TITLE_EDIT as usize {
                let _ = PostMessageW(
                    Some(parent),
                    WM_COMMAND,
                    WPARAM(((EN_CHANGE as usize) << 16) | TITLE_EDIT as usize),
                    LPARAM(hwnd.0 as isize),
                );
            }
            return result;
        }
        if msg == WM_KILLFOCUS {
            let result = DefSubclassProc(hwnd, msg, w, l);
            COUNTDOWN_IME.with(|ime| ime.set(false));
            return result;
        }
        let composing = countdown_composing();
        let guarded = countdown_confirming_ime();
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        if msg == WM_KEYDOWN && !composing {
            if w.0 == VK_TAB.0 as usize {
                let target = if subclass_id == TITLE_EDIT as usize {
                    DATE_EDIT
                } else {
                    TITLE_EDIT
                };
                if let Ok(edit) = GetDlgItem(Some(parent), target as i32) {
                    let _ = SetFocus(Some(edit));
                }
                return LRESULT(0);
            }
            let command = if w.0 == VK_ESCAPE.0 as usize && !guarded {
                Some(CANCEL_COMMAND)
            } else if w.0 == VK_RETURN.0 as usize
                && !guarded
                && (subclass_id == DATE_EDIT as usize || ctrl)
            {
                Some(SAVE_COMMAND)
            } else {
                None
            };
            if let Some(command) = command {
                let _ = PostMessageW(
                    Some(parent),
                    WM_COMMAND,
                    WPARAM(command as usize),
                    LPARAM(0),
                );
                return LRESULT(0);
            }
        }
        if msg == WM_CHAR
            && !composing
            && (w.0 == 27
                || w.0 == 9
                || ((w.0 == 13 || w.0 == 10) && (subclass_id == DATE_EDIT as usize || ctrl)))
        {
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct HiddenWindow(HWND);

    impl Drop for HiddenWindow {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    fn date(value: &str) -> NaiveDate {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap()
    }
    fn event(id: i64, target: &str, order: i32) -> CountdownEvent {
        CountdownEvent {
            id,
            title: format!("事件{id}"),
            target_date: date(target),
            sort_order: order,
        }
    }

    #[test]
    fn countdown_sort_puts_today_and_upcoming_before_recent_past() {
        let today = date("2026-12-07");
        let events = vec![
            event(1, "2026-12-05", 0),
            event(2, "2027-01-01", 0),
            event(3, "2026-12-07", 0),
            event(4, "2026-12-06", 0),
            event(5, "2026-12-08", 1),
        ];
        let ids: Vec<_> = sorted_countdown_events(&events, today)
            .into_iter()
            .map(|event| event.id)
            .collect();
        assert_eq!(ids, [3, 5, 2, 4, 1]);
        assert_eq!(events[0].id, 1, "sorting must not mutate the stored list");
    }

    #[test]
    fn equal_date_countdowns_use_order_then_id() {
        let today = date("2026-12-07");
        let events = vec![
            event(4, "2026-12-08", 1),
            event(2, "2026-12-08", 0),
            event(1, "2026-12-08", 0),
            event(3, "2026-12-06", 2),
            event(5, "2026-12-06", 1),
        ];
        let ids: Vec<_> = sorted_countdown_events(&events, today)
            .into_iter()
            .map(|event| event.id)
            .collect();
        assert_eq!(ids, [1, 2, 4, 5, 3]);
    }

    #[test]
    fn countdown_badges_cover_today_future_past_and_leap_day() {
        let today = date("2026-12-07");
        assert_eq!(countdown_badge_text(today, today), "今天");
        assert_eq!(countdown_badge_text(date("2026-12-08"), today), "还有 1 天");
        assert_eq!(
            countdown_badge_text(date("2026-12-06"), today),
            "已过去 1 天"
        );
        assert_eq!(
            countdown_badge_text(date("2028-03-01"), date("2028-02-28")),
            "还有 2 天"
        );
        assert_eq!(
            countdown_badge_text(date("2027-01-01"), date("2026-12-31")),
            "还有 1 天"
        );
    }

    #[test]
    fn countdown_dates_accept_common_formats_and_reject_invalid_values() {
        for (input, expected) in [
            ("2028-02-29", "2028-02-29"),
            ("2026-2-09", "2026-02-09"),
            ("2026-12-7", "2026-12-07"),
            ("2026/12/07", "2026-12-07"),
            ("2026/5/1", "2026-05-01"),
            ("2026.5.1", "2026-05-01"),
            ("20260501", "2026-05-01"),
            (" 2026-12-07 ", "2026-12-07"),
            ("\t2028/2/29\r\n", "2028-02-29"),
            ("0001-1-1", "0001-01-01"),
            ("99991231", "9999-12-31"),
        ] {
            let parsed = parse_countdown_date(input);
            assert_eq!(parsed, Some(date(expected)), "{input}");
            assert_eq!(parsed.unwrap().to_string(), expected);
        }
        for value in [
            "2026-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "2026-05-00",
            "2026-05/01",
            "2026/05.01",
            "26-05-01",
            "2026-005-01",
            "0000-01-01",
            "",
            "   ",
            "2026年5月1日",
            "２０２６-０５-０１",
            "2026-12-07-01",
            "2026--12-07",
            "2026- 5-01",
            "202651",
            "202605001",
        ] {
            assert!(parse_countdown_date(value).is_none(), "{value}");
        }
    }

    #[test]
    fn picker_month_steps_cross_years_and_clamp_at_supported_bounds() {
        for (year, month, delta, expected) in [
            (2026, 5, 1, (2026, 6)),
            (2026, 5, -1, (2026, 4)),
            (2026, 12, 1, (2027, 1)),
            (2026, 1, -1, (2025, 12)),
            (2026, 2, 12, (2027, 2)),
            (2026, 2, -12, (2025, 2)),
            (1901, 1, -1, (1901, 1)),
            (2100, 12, 1, (2100, 12)),
            (1901, 6, -12, (1901, 1)),
            (2100, 6, 12, (2100, 12)),
            (2026, 5, i32::MIN, (1901, 1)),
            (2026, 5, i32::MAX, (2100, 12)),
        ] {
            assert_eq!(step_picker_month(year, month, delta), expected);
        }
    }

    #[test]
    fn dynamic_rows_grow_with_wrapped_title_measurements() {
        assert_eq!(countdown_row_height_from_title(18.0), 64.0);
        assert_eq!(countdown_row_height_from_title(38.4), 75.0);
        assert!(countdown_row_height_from_title(180.0) > countdown_row_height_from_title(36.0));
        assert_eq!(countdown_row_height_from_title(f32::NAN), 64.0);
        let title = "这是需要完整显示而不是省略号截断的很长倒计时事项。".repeat(6);
        let narrow = countdown_row_height(&title, 120.0);
        let wide = countdown_row_height(&title, 240.0);
        assert!(
            narrow > wide,
            "a narrower row must allocate more wrapped-title height"
        );
        assert!(
            wide > 64.0,
            "long titles must not retain a fixed single-line row"
        );
    }

    #[test]
    fn editor_autogrows_but_keeps_date_and_buttons_accessible() {
        assert_eq!(editor_title_frame_height("", 264.0), TITLE_FRAME_MIN_H);
        assert_eq!(
            editor_title_frame_height("短标题", 264.0),
            TITLE_FRAME_MIN_H
        );
        let title = "多行事项\n".repeat(30);
        assert_eq!(editor_title_frame_height(&title, 264.0), TITLE_FRAME_MAX_H);
        for title_h in [TITLE_FRAME_MIN_H, 110.0, TITLE_FRAME_MAX_H] {
            let layout = CountdownEditorLayout::new(320.0, title_h, None);
            assert!(layout.date_frame.top > layout.title_frame.bottom);
            assert!(layout.save.top > layout.date_frame.bottom);
            assert!(layout.save.bottom <= layout.total_height);
            assert_eq!(layout.total_height, 190.0 + title_h);
            assert!(layout.picker_box.is_none());
            assert_inside(layout.date_frame, layout.date_edit);
            assert_inside(layout.date_frame, layout.date_picker_btn);
            assert!(countdown_intersection(layout.date_edit_hit, layout.date_picker_btn).is_none());
        }
    }

    #[test]
    fn title_height_uses_content_padding_and_safe_minimum_and_maximum() {
        for content_h in [0.0, -10.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                editor_title_frame_height_from_content(content_h),
                TITLE_FRAME_MIN_H
            );
        }
        assert_eq!(editor_title_frame_height_from_content(24.5), 41.0);
        assert_eq!(editor_title_frame_height_from_content(100.0), 116.0);
        assert_eq!(
            editor_title_frame_height_from_content(1_000.0),
            TITLE_FRAME_MAX_H
        );
    }

    #[test]
    fn native_title_autoheight_tracks_content_shrinks_and_resets_top_scroll() -> Result<()> {
        use windows::Win32::UI::Controls::{EM_GETFIRSTVISIBLELINE, EM_LINESCROLL};

        let parent = HiddenWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Countdown title autoheight regression"),
                WS_POPUP,
                0,
                0,
                500,
                500,
                None,
                None,
                None,
                None,
            )?
        });
        let scale = 1.5;
        let edit = borderless_multiline_edit(
            parent.0,
            "",
            TITLE_EDIT,
            (0, 0, 264, 24),
            false,
            scale,
            TITLE_SIZE,
        );
        assert!(!edit.is_invalid());
        assert_eq!(
            editor_title_frame_height(&text(edit), 264.0),
            TITLE_FRAME_MIN_H
        );
        set_text(edit, "短事项");
        let short_h = measure_edit_content_height(edit, scale);
        assert_eq!(
            editor_title_frame_height_from_content(short_h),
            TITLE_FRAME_MIN_H
        );
        for draft in [
            "这是一段足够长的中文事项输入内容，需要在当前输入框宽度中自动换行并增加可见高度。"
                .to_owned(),
            "1234567890".repeat(6),
            "第一行\r\n第二行\r\n第三行".to_owned(),
        ] {
            set_edit_vscroll(edit, false);
            set_text(edit, &draft);
            let measured = measure_edit_content_height(edit, scale);
            let frame_h = editor_title_frame_height_from_content(measured);
            assert!(measured > short_h, "draft={draft:?}, measured={measured}");
            assert!(
                frame_h > TITLE_FRAME_MIN_H,
                "draft={draft:?}, height={frame_h}"
            );
            let layout = CountdownEditorLayout::new(EDITOR_W, frame_h, None);
            let edit_rect = layout.title_frame.inset(8.0);
            assert!(edit_rect.height() + 0.1 >= measured);
            unsafe {
                SetWindowPos(
                    edit,
                    None,
                    0,
                    0,
                    client(edit).right,
                    (edit_rect.height() * scale).round() as i32,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
            }
            sync_edit_scroll_top(edit);
            assert!(client(edit).bottom as f32 / scale + 0.1 >= measured);
        }
        set_text(edit, "第一行\r\n第二行\r\n第三行");
        let measured = measure_edit_content_height(edit, scale);
        unsafe {
            SetWindowPos(
                edit,
                None,
                0,
                0,
                client(edit).right,
                ((TITLE_FRAME_MIN_H - TITLE_FRAME_PAD) * scale).round() as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
            SendMessageW(edit, EM_LINESCROLL, Some(WPARAM(0)), Some(LPARAM(2)));
            assert!(SendMessageW(edit, EM_GETFIRSTVISIBLELINE, None, None).0 > 0);
            let frame_h = editor_title_frame_height_from_content(measured);
            SetWindowPos(
                edit,
                None,
                0,
                0,
                client(edit).right,
                ((frame_h - TITLE_FRAME_PAD) * scale).round() as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
            sync_edit_scroll_top(edit);
            assert_eq!(SendMessageW(edit, EM_GETFIRSTVISIBLELINE, None, None).0, 0);
        }
        set_text(edit, &"多行事项\r\n".repeat(30));
        let measured = measure_edit_content_height(edit, scale);
        assert_eq!(
            editor_title_frame_height_from_content(measured),
            TITLE_FRAME_MAX_H
        );
        assert!(measured > TITLE_FRAME_MAX_H - TITLE_FRAME_PAD);
        set_text(edit, "短事项");
        let shrunk_h =
            editor_title_frame_height_from_content(measure_edit_content_height(edit, scale));
        assert_eq!(shrunk_h, TITLE_FRAME_MIN_H);
        unsafe {
            SetWindowPos(
                edit,
                None,
                0,
                0,
                client(edit).right,
                ((shrunk_h - TITLE_FRAME_PAD) * scale).round() as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
            sync_edit_scroll_top(edit);
            assert_eq!(SendMessageW(edit, EM_GETFIRSTVISIBLELINE, None, None).0, 0);
        }
        assert_eq!(
            client(edit).bottom as f32 / scale + TITLE_FRAME_PAD,
            TITLE_FRAME_MIN_H
        );
        Ok(())
    }

    fn assert_inside(outer: R, inner: R) {
        let epsilon = 0.001;
        assert!(inner.width() > 0.0 && inner.height() > 0.0, "{inner:?}");
        assert!(inner.left >= outer.left - epsilon, "{inner:?} in {outer:?}");
        assert!(inner.top >= outer.top - epsilon, "{inner:?} in {outer:?}");
        assert!(
            inner.right <= outer.right + epsilon,
            "{inner:?} in {outer:?}"
        );
        assert!(
            inner.bottom <= outer.bottom + epsilon,
            "{inner:?} in {outer:?}"
        );
    }

    #[test]
    fn expanded_editor_preserves_picker_and_footer_on_short_screens() {
        for max_h in [414.0, 430.0, 500.0, 800.0] {
            for raw_title_h in [TITLE_FRAME_MIN_H, 75.0, 110.0, TITLE_FRAME_MAX_H] {
                let (closed_title_h, closed_picker_h) =
                    resolve_editor_heights(raw_title_h, false, max_h);
                let closed = CountdownEditorLayout::new(320.0, closed_title_h, closed_picker_h);
                assert!(closed.picker_box.is_none());
                assert!(closed_title_h <= raw_title_h);
                assert!(closed.save.bottom <= closed.total_height);
                assert!(closed.total_height <= max_h);
                let (title_h, picker_h) = resolve_editor_heights(raw_title_h, true, max_h);
                assert!((40.0..=raw_title_h).contains(&title_h));
                assert!((PICKER_MIN_H..=PICKER_H).contains(&picker_h.unwrap()));
                let layout = CountdownEditorLayout::new(320.0, title_h, picker_h);
                assert!(layout.total_height <= max_h);
                assert!(layout.save.bottom <= layout.total_height);
                let panel = layout.picker_box.unwrap();
                assert!(panel.top > layout.date_frame.bottom);
                assert!(layout.error.top > panel.bottom);
                assert!(layout.cancel.top > layout.error.bottom);
                assert!(layout.save.top > layout.error.bottom);
                assert!(countdown_intersection(layout.cancel, layout.save).is_none());
                assert_inside(layout.date_frame, layout.date_edit);
                assert_inside(layout.date_frame, layout.date_picker_btn);
                assert!(
                    countdown_intersection(layout.date_edit_hit, layout.date_picker_btn).is_none()
                );
                let picker = CountdownDatePickerLayout::new(panel);
                assert_inside(panel, picker.grid);
                assert_inside(panel, picker.today_btn);
                assert!(picker.today_btn.bottom < layout.save.top);
            }
        }
        assert_eq!(
            resolve_editor_heights(110.0, true, 800.0),
            (110.0, Some(PICKER_H))
        );
        assert_eq!(
            resolve_editor_heights(110.0, true, 500.0),
            (66.0, Some(PICKER_H))
        );
        assert_eq!(
            resolve_editor_heights(110.0, true, 430.0),
            (40.0, Some(192.0))
        );
        assert_eq!(
            resolve_editor_heights(110.0, true, 414.0),
            (40.0, Some(PICKER_MIN_H))
        );
        assert_eq!(resolve_editor_heights(110.0, false, 430.0), (110.0, None));
        assert_eq!(resolve_editor_heights(220.0, false, 320.0), (130.0, None));
        assert_eq!(resolve_editor_heights(220.0, false, 230.0), (40.0, None));
        assert_eq!(
            resolve_editor_heights(220.0, true, 800.0),
            (220.0, Some(PICKER_H))
        );
        // Retain a complete minimum layout rather than clip the editor's footer.
        assert_eq!(
            resolve_editor_heights(110.0, true, 300.0),
            (40.0, Some(PICKER_MIN_H))
        );
    }

    #[test]
    fn picker_controls_and_all_six_date_rows_fit_without_overlapping() {
        for height in [PICKER_MIN_H, 192.0, 216.0, PICKER_H] {
            let panel = rect(20.0, 178.0, 300.0, 178.0 + height);
            let layout = CountdownDatePickerLayout::new(panel);
            let regions = [
                layout.prev_year,
                layout.prev_month,
                layout.header_title,
                layout.next_month,
                layout.next_year,
                layout.weekday_row,
                layout.grid,
                layout.today_hint,
                layout.today_btn,
            ];
            for (index, region) in regions.into_iter().enumerate() {
                assert_inside(panel, region);
                for other in &regions[index + 1..] {
                    assert!(countdown_intersection(region, *other).is_none());
                }
            }
            assert!(layout.grid.bottom < layout.divider_y);
            assert!(layout.divider_y + 1.0 < layout.today_btn.top);
            for index in 0..42 {
                let cell = layout.cell_rect(index).inset(1.5);
                assert_inside(layout.grid, cell);
                for other in index + 1..42 {
                    assert!(
                        countdown_intersection(cell, layout.cell_rect(other).inset(1.5)).is_none()
                    );
                }
            }
            if height == PICKER_H {
                assert_eq!(layout.grid.height(), 144.0);
            } else if height == PICKER_MIN_H {
                assert_eq!(layout.grid.height(), 101.0);
            }
        }
    }

    #[test]
    fn clipped_countdown_targets_cannot_hit_outside_viewport() {
        let viewport = rect(10.0, 60.0, 250.0, 150.0);
        assert_eq!(
            countdown_intersection(rect(20.0, 140.0, 40.0, 170.0), viewport),
            Some(rect(20.0, 140.0, 40.0, 150.0))
        );
        assert!(countdown_intersection(rect(20.0, 150.0, 40.0, 170.0), viewport).is_none());
    }
}
