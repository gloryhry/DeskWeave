use super::*;
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

const TITLE_EDIT: u32 = 31001;
const DATE_EDIT: u32 = 31002;
const SAVE_COMMAND: u32 = 31003;
const CANCEL_COMMAND: u32 = 31004;
const HEADER_H: f32 = 46.0;
const TITLE_SIZE: f32 = 13.0;
const EDITOR_W: f32 = 320.0;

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
    loading: bool,
}

#[derive(Clone, Copy)]
struct CountdownEditorLayout {
    title_frame: R,
    date_label: R,
    date_frame: R,
    error: R,
    cancel: R,
    save: R,
}

impl CountdownEditorLayout {
    fn new(w: f32, title_frame_h: f32) -> Self {
        let right = (w - 20.0).max(21.0);
        let title_bottom = 70.0 + title_frame_h;
        Self {
            title_frame: rect(20.0, 70.0, right, title_bottom),
            date_label: rect(20.0, title_bottom + 10.0, right, title_bottom + 26.0),
            date_frame: rect(20.0, title_bottom + 28.0, right, title_bottom + 60.0),
            error: rect(20.0, title_bottom + 63.0, right, title_bottom + 79.0),
            cancel: rect(
                right - 148.0,
                title_bottom + 82.0,
                right - 78.0,
                title_bottom + 112.0,
            ),
            save: rect(
                right - 70.0,
                title_bottom + 82.0,
                right,
                title_bottom + 112.0,
            ),
        }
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

fn editor_title_frame_height(title: &str, edit_width: f32) -> f32 {
    let measured = deskweave_render::measure_wrapped_text_height(
        title,
        edit_width.max(1.0),
        TextStyle {
            size: TITLE_SIZE,
            wrap: true,
            ..Default::default()
        },
    );
    (measured.ceil() + 16.0).clamp(40.0, 110.0)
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
    // chrono accepts non-padded components, which are not the promised format.
    let parsed = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    (value.len() == 10 && parsed.to_string() == value).then_some(parsed)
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
            CountdownAction::EditorCancel => self.countdown_editor_escape(),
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
        let date = event
            .as_ref()
            .map(|event| event.target_date)
            .unwrap_or_else(|| Local::now().date_naive())
            .to_string();
        let title_frame_h = editor_title_frame_height(&title, EDITOR_W - 56.0);
        self.countdown_ui.editor = Some(CountdownEditor {
            event,
            title,
            date,
            error: None,
            title_frame_h,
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
        let height = (height.clamp(230.0, 300.0) * scale).round() as i32;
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
        let fields = CountdownEditorLayout::new(w, editor.title_frame_h);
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
            fields.date_frame,
            CountdownAction::EditorFocus(DATE_EDIT),
        );
        c.pop_clip();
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
        let title = self
            .controls
            .get(&TITLE_EDIT)
            .copied()
            .map(text)
            .unwrap_or_else(|| editor.title.clone());
        let title_frame_h = editor_title_frame_height(&title, EDITOR_W - 56.0);
        let target = self.countdown_editor_target_rect(190.0 + title_frame_h)?;
        self.countdown_ui.laying_out_editor = true;
        if let Some(editor) = self.countdown_ui.editor.as_mut() {
            editor.title_frame_h = title_frame_h;
        }
        let result = (|| -> Result<()> {
            self.reposition_pane(hwnd, target)?;
            let fields = CountdownEditorLayout::new(EDITOR_W, title_frame_h);
            for (id, r) in [
                (TITLE_EDIT, fields.title_frame.inset(8.0)),
                (
                    DATE_EDIT,
                    rect(
                        fields.date_frame.left + 8.0,
                        fields.date_frame.top + 6.0,
                        fields.date_frame.right - 8.0,
                        fields.date_frame.bottom - 6.0,
                    ),
                ),
            ] {
                if let Some(edit) = self.controls.get(&id) {
                    unsafe {
                        SetWindowPos(
                            *edit,
                            None,
                            (r.left * self.dpi).round() as i32,
                            (r.top * self.dpi).round() as i32,
                            (r.width() * self.dpi).round().max(1.0) as i32,
                            (r.height() * self.dpi).round().max(1.0) as i32,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        )?;
                        let _ = ShowWindow(*edit, SW_SHOWNOACTIVATE);
                        let _ = InvalidateRect(Some(*edit), None, true);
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
                self.countdown_editor_escape();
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
            Some("请输入有效日期，格式为 YYYY-MM-DD")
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

    pub(super) fn countdown_editor_escape(&mut self) {
        if !countdown_composing() && !countdown_confirming_ime() {
            self.close_countdown_editor();
        }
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
    fn countdown_dates_require_exact_valid_iso_format() {
        assert!(parse_countdown_date("2028-02-29").is_some());
        for value in [
            "2026-02-29",
            "2026-2-09",
            "2026-12-7",
            "2026/12/07",
            " 2026-12-07",
            "2026-12-07 ",
            "",
            "2026-13-01",
        ] {
            assert!(parse_countdown_date(value).is_none(), "{value}");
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
        assert_eq!(editor_title_frame_height("短标题", 264.0), 40.0);
        let title = "多行事项\n".repeat(30);
        assert_eq!(editor_title_frame_height(&title, 264.0), 110.0);
        for title_h in [40.0, 75.0, 110.0] {
            let layout = CountdownEditorLayout::new(320.0, title_h);
            assert!(layout.date_frame.top > layout.title_frame.bottom);
            assert!(layout.save.top > layout.date_frame.bottom);
            assert!(layout.save.bottom <= 190.0 + title_h);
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
