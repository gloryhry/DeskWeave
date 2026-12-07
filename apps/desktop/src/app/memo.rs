use super::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

const NOTE_EDIT: u32 = 30001;
const ADD_EDIT: u32 = 30002;
const ADD_COMMAND: u32 = 30003;
const CLOSE_COMMAND: u32 = 30004;
const SAVE_TIMER: usize = 2;
const EXPAND_SECONDS: f32 = 0.150;
const ROW_H: f32 = 34.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MemoAction {
    Pin,
    Close,
    Color(usize),
    CustomColor,
    ToggleTodo(i64),
    DeleteTodo(i64),
    AddTodo,
    ToggleNote,
}

struct MemoAnimation {
    started: Instant,
    from: f32,
    to: f32,
    closing: bool,
    anchor: host::Rect,
}

#[derive(Default)]
pub(super) struct MemoUi {
    pub(super) modal_open: bool,
    pub(super) year_scroll_max: f32,
    pub(super) month_wheel_remainder: f32,
    pub(super) year_scrollbar_interaction: Option<Instant>,
    animation: Option<MemoAnimation>,
    note_expanded: bool,
    note: String,
    last_saved_note: String,
    color: Option<String>,
    holiday: Option<HolidayDay>,
    scroll_y: f32,
    scroll_max: f32,
    scroll_viewport: R,
    scrollbar_interaction: Option<Instant>,
    loading: bool,
    last_date_switch: Option<Instant>,
    focus_after_animation: bool,
    save_error: Option<String>,
    ime_enter_guard: Option<Instant>,
    drafts: HashMap<NaiveDate, String>,
}

#[derive(Clone, Copy)]
struct MemoLayout {
    left: f32,
    right: f32,
    colors_y: f32,
    todo_title_y: f32,
    todos: R,
    note_header: R,
    note_edit: R,
    add_frame: R,
    add_edit: R,
}

impl MemoLayout {
    fn new(w: f32, h: f32, note_expanded: bool) -> Self {
        let left = 20.0_f32.min((w / 9.0).max(14.0));
        let right = (w - left).max(left + 1.0);
        let add_frame = rect(left, (h - 52.0).max(152.0), right, (h - 16.0).max(188.0));
        let note_header_y = add_frame.top - if note_expanded { 120.0 } else { 32.0 };
        let note_header = rect(left, note_header_y, right, note_header_y + 24.0);
        let note_edit = rect(
            left + 1.0,
            note_header.bottom + 2.0,
            right - 1.0,
            note_header.bottom + 90.0,
        );
        let todo_title_y = 117.0;
        let todo_bottom = (note_header.top - 8.0).max(148.0);
        Self {
            left,
            right,
            colors_y: 85.0,
            todo_title_y,
            todos: rect(left - 4.0, 145.0, right + 4.0, todo_bottom),
            note_header,
            note_edit,
            add_frame,
            add_edit: rect(
                add_frame.left + 31.0,
                add_frame.top + 8.0,
                add_frame.right - 9.0,
                add_frame.bottom - 6.0,
            ),
        }
    }
}

impl App {
    pub(super) fn draw_memo(&mut self, c: &mut Canvas, i: usize, w: f32, h: f32) -> Result<()> {
        let Some(date) = self.memo_date else {
            return Ok(());
        };
        let theme = self.theme();
        self.draw_frosted_full(c, self.panes[i].hwnd, w, h);
        let layout = MemoLayout::new(w, h, self.memo_ui.note_expanded);
        c.push_clip(rect(0.0, 0.0, w, h));
        c.text_styled(
            &format!("{}月{}日", date.month(), date.day()),
            rect(layout.left, 14.0, layout.right - 66.0, 43.0),
            TextStyle {
                size: 20.0,
                weight: FontWeight::SemiBold,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.ink,
        );
        let weekday = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"]
            [date.weekday().num_days_from_monday() as usize];
        let (lunar, term) = CalendarService::lunar_label(date);
        let mut subtitle = format!("{}年 · {weekday}", date.year());
        if !lunar.is_empty() {
            subtitle.push_str(&format!(" · {lunar}"));
        }
        if !term.is_empty() {
            subtitle.push_str(&format!(" · {term}"));
        }
        c.text_styled(
            &subtitle,
            rect(layout.left, 44.0, layout.right, 65.0),
            TextStyle {
                size: 11.0,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.muted,
        );
        for (r, glyph, action) in [
            (
                rect(layout.right - 60.0, 15.0, layout.right - 32.0, 43.0),
                if self.memo_pinned {
                    Glyph::PinFilled
                } else {
                    Glyph::Pin
                },
                MemoAction::Pin,
            ),
            (
                rect(layout.right - 28.0, 15.0, layout.right, 43.0),
                Glyph::Close,
                MemoAction::Close,
            ),
        ] {
            widgets::draw_button(
                c,
                &theme,
                r,
                "",
                Some(glyph),
                ButtonKind::Ghost,
                self.memo_state(i, &action),
            );
            self.memo_hit(i, r, action);
        }
        let available = (layout.right - layout.left).max(1.0);
        let pitch = (available / 9.0).min(34.0);
        let color_r = (pitch / 2.0 - 3.0).clamp(5.0, 10.0);
        for (index, value) in PALETTE.iter().enumerate() {
            let cx = layout.left + pitch * (index as f32 + 0.5);
            let cy = layout.colors_y;
            c.fill_circle(cx, cy, color_r, hex(value));
            let selected = self
                .memo_ui
                .color
                .as_deref()
                .is_some_and(|current| current.eq_ignore_ascii_case(value));
            let hovered = self.memo_state(i, &MemoAction::Color(index)).hovered;
            if selected || hovered {
                c.stroke_circle(
                    cx,
                    cy,
                    color_r + 3.0,
                    if selected { 1.7 } else { 1.0 },
                    if selected { hex(value) } else { theme.dimmed },
                );
            }
            self.memo_hit(
                i,
                rect(cx - pitch / 2.0, cy - 16.0, cx + pitch / 2.0, cy + 16.0),
                MemoAction::Color(index),
            );
        }
        let custom_x = layout.left + pitch * 8.5;
        c.rainbow_circle(custom_x, layout.colors_y, color_r);
        let custom_selected = self
            .memo_ui
            .color
            .as_deref()
            .filter(|value| !PALETTE.iter().any(|p| p.eq_ignore_ascii_case(value)));
        if let Some(value) = custom_selected {
            c.fill_circle(
                custom_x,
                layout.colors_y,
                (color_r - 3.0).max(2.0),
                hex(value),
            );
            c.stroke_circle(custom_x, layout.colors_y, color_r + 3.0, 1.7, theme.accent);
        } else if self.memo_state(i, &MemoAction::CustomColor).hovered {
            c.stroke_circle(custom_x, layout.colors_y, color_r + 3.0, 1.0, theme.dimmed);
        }
        self.memo_hit(
            i,
            rect(
                custom_x - pitch / 2.0,
                layout.colors_y - 16.0,
                custom_x + pitch / 2.0,
                layout.colors_y + 16.0,
            ),
            MemoAction::CustomColor,
        );
        c.fill_rect(rect(layout.left, 108.0, layout.right, 109.0), theme.divider);
        let unfinished = self.memo_todos.iter().filter(|todo| !todo.is_done).count();
        let heading = if self.memo_todos.is_empty() {
            "待办".to_owned()
        } else {
            format!("待办  {unfinished}/{}", self.memo_todos.len())
        };
        c.text_styled(
            &heading,
            rect(
                layout.left,
                layout.todo_title_y,
                layout.right,
                layout.todo_title_y + 21.0,
            ),
            TextStyle {
                size: 12.0,
                weight: FontWeight::Medium,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.muted,
        );
        self.memo_ui.scroll_viewport = layout.todos;
        self.memo_ui.scroll_max =
            (self.memo_todos.len() as f32 * ROW_H - layout.todos.height()).max(0.0);
        self.memo_ui.scroll_y = self.memo_ui.scroll_y.clamp(0.0, self.memo_ui.scroll_max);
        c.push_clip(layout.todos);
        if self.memo_todos.is_empty() {
            c.text_styled(
                "还没有待办，记下今天的小目标",
                layout.todos,
                TextStyle {
                    size: 12.0,
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                theme.dimmed,
            );
        }
        for n in 0..self.memo_todos.len() {
            let todo = self.memo_todos[n].clone();
            let y = layout.todos.top + n as f32 * ROW_H - self.memo_ui.scroll_y;
            let row = rect(layout.todos.left, y, layout.todos.right, y + ROW_H - 1.0);
            if row.bottom <= layout.todos.top || row.top >= layout.todos.bottom {
                continue;
            }
            let toggle = MemoAction::ToggleTodo(todo.id);
            let delete = MemoAction::DeleteTodo(todo.id);
            let mouse = self.panes[i].mouse;
            let hovered =
                contains(row, mouse.0, mouse.1) && contains(layout.todos, mouse.0, mouse.1);
            if hovered {
                c.round_rect(row, 6.0, theme.hover_fill);
            }
            let checkbox = rect(layout.left - 4.0, y + 5.0, layout.left + 20.0, y + 29.0);
            widgets::draw_checkbox(
                c,
                &theme,
                checkbox,
                todo.is_done,
                self.memo_state(i, &toggle),
            );
            c.text_styled(
                &todo.content,
                rect(layout.left + 28.0, y + 3.0, layout.right - 28.0, y + 31.0),
                TextStyle {
                    size: 13.0,
                    valign: VAlign::Center,
                    strikethrough: todo.is_done,
                    ..Default::default()
                },
                if todo.is_done {
                    theme.dimmed
                } else {
                    theme.ink
                },
            );
            let delete_r = rect(layout.right - 24.0, y + 5.0, layout.right, y + 29.0);
            if hovered || self.memo_state(i, &delete).focused {
                widgets::draw_button(
                    c,
                    &theme,
                    delete_r,
                    "",
                    Some(Glyph::Trash),
                    ButtonKind::Ghost,
                    self.memo_state(i, &delete),
                );
            }
            if let Some(hit) = memo_intersection(delete_r, layout.todos) {
                self.memo_hit(i, hit, delete);
            }
            if let Some(hit) = memo_intersection(
                rect(row.left, row.top, delete_r.left, row.bottom),
                layout.todos,
            ) {
                self.memo_hit(i, hit, toggle);
            }
        }
        c.pop_clip();
        let scrollbar_hover = self.panes[i].mouse.0 >= layout.todos.right - 4.0
            && contains(layout.todos, self.panes[i].mouse.0, self.panes[i].mouse.1);
        widgets::draw_scrollbar(
            c,
            &theme,
            rect(
                layout.todos.right + 3.0,
                layout.todos.top,
                layout.todos.right + 6.0,
                layout.todos.bottom,
            ),
            self.memo_todos.len() as f32 * ROW_H,
            self.memo_ui.scroll_y,
            scrollbar_hover,
            if scrollbar_hover {
                1.0
            } else {
                calendar::scroll_alpha(self.memo_ui.scrollbar_interaction)
            },
        );
        let note_state = self.memo_state(i, &MemoAction::ToggleNote);
        if note_state.hovered {
            c.round_rect(layout.note_header, 5.0, theme.hover_fill);
        }
        c.glyph(
            Glyph::Pencil,
            rect(
                layout.left,
                layout.note_header.top + 5.0,
                layout.left + 13.0,
                layout.note_header.top + 18.0,
            ),
            theme.muted,
            1.3,
        );
        c.text_styled(
            "随记",
            rect(
                layout.left + 20.0,
                layout.note_header.top,
                layout.right - 20.0,
                layout.note_header.bottom,
            ),
            TextStyle {
                size: 12.0,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.muted,
        );
        c.glyph(
            if self.memo_ui.note_expanded {
                Glyph::ChevronUp
            } else {
                Glyph::ChevronDown
            },
            rect(
                layout.right - 15.0,
                layout.note_header.top + 6.0,
                layout.right - 3.0,
                layout.note_header.top + 18.0,
            ),
            theme.muted,
            1.3,
        );
        self.memo_hit(i, layout.note_header, MemoAction::ToggleNote);
        if self.memo_ui.note_expanded {
            let frame = rect(
                layout.note_edit.left - 5.0,
                layout.note_edit.top - 5.0,
                layout.note_edit.right + 5.0,
                layout.note_edit.bottom + 5.0,
            );
            c.round_rect(frame, 6.0, theme.settings_card_bg);
            c.stroke_round_rect(frame, 6.0, 1.0, theme.divider);
        }
        c.round_rect(layout.add_frame, 8.0, theme.settings_card_bg);
        c.stroke_round_rect(layout.add_frame, 8.0, 1.0, theme.divider);
        c.glyph(
            Glyph::Plus,
            rect(
                layout.add_frame.left + 10.0,
                layout.add_frame.top + 11.0,
                layout.add_frame.left + 24.0,
                layout.add_frame.top + 25.0,
            ),
            theme.dimmed,
            1.4,
        );
        if self.memo_ui.animation.is_some() {
            if self.memo_ui.note_expanded {
                c.text_styled(
                    &self.memo_ui.note,
                    layout.note_edit,
                    TextStyle {
                        size: 12.0,
                        wrap: true,
                        ..Default::default()
                    },
                    theme.ink,
                );
            }
            c.text_styled(
                "添加新待办，回车添加…",
                layout.add_edit,
                TextStyle {
                    size: 12.0,
                    ..Default::default()
                },
                theme.dimmed,
            );
        }
        if self.memo_ui.save_error.is_some() {
            c.text_styled(
                "保存失败，内容已保留",
                rect(layout.left, 102.0, layout.right, 117.0),
                TextStyle {
                    size: 10.0,
                    align: TextAlign::Right,
                    ..Default::default()
                },
                theme.holiday_off_badge,
            );
        }
        c.pop_clip();
        Ok(())
    }

    fn memo_state(&self, i: usize, action: &MemoAction) -> WidgetState {
        let action = Action::Memo(action.clone());
        WidgetState {
            hovered: self.panes[i].hovered.as_ref() == Some(&action),
            focused: self.panes[i].focused.as_ref() == Some(&action),
            ..Default::default()
        }
    }

    fn memo_hit(&mut self, i: usize, r: R, action: MemoAction) {
        self.panes[i].hits.push(Hit {
            rect: r,
            action: Action::Memo(action),
        });
    }

    pub(super) fn open_memo(&mut self, date: Option<NaiveDate>) -> Result<()> {
        if self.memo_ui.modal_open {
            return Ok(());
        }
        // A focus-lost edit cannot keep a stale IME flag blocking lifecycle saves.
        if self.ime {
            let focus = unsafe { GetFocus() };
            let editing = [NOTE_EDIT, ADD_EDIT]
                .iter()
                .any(|id| self.controls.get(id) == Some(&focus));
            if editing {
                self.pending_date = Some(date);
                return Ok(());
            }
            self.ime = false;
        }
        self.flush_memo()?;
        if let Some(old_date) = self.memo_date
            && let Some(edit) = self.controls.get(&ADD_EDIT)
        {
            self.memo_ui.drafts.insert(old_date, text(*edit));
        }
        if date.is_none() {
            if let Some(hwnd) = self.window(MEMO) {
                if self
                    .memo_ui
                    .animation
                    .as_ref()
                    .is_some_and(|anim| anim.closing)
                {
                    return Ok(());
                }
                self.memo_ui.focus_after_animation = false;
                self.start_memo_animation(hwnd, true)?;
            }
            return Ok(());
        }
        let date = date.unwrap();
        let same = self.memo_date == Some(date);
        let day = if same {
            None
        } else {
            Some(self.store.day(date).context("读取日期备忘失败")?)
        };
        self.memo_ui.last_date_switch = Some(Instant::now());
        self.pending_date = None;
        self.memo_ui.focus_after_animation = true;
        let created = self.window(MEMO).is_none();
        let hwnd = if let Some(hwnd) = self.window(MEMO) {
            hwnd
        } else {
            let target = self.memo_target_rect(390.0)?;
            let hwnd = self.new_pane(MEMO, "日期备忘", target, false)?;
            set_window_dark_titlebar(hwnd, self.theme().is_dark);
            set_window_rounded_corners(hwnd, true);
            hwnd
        };
        self.memo_date = Some(date);
        if let Some(day) = day {
            self.build_memo(hwnd, &day)?;
        } else if created {
            let day = self.store.day(date)?;
            self.build_memo(hwnd, &day)?;
        }
        set_text(hwnd, &format!("{}月{}日 · 备忘", date.month(), date.day()));
        let animate_open = created
            || self
                .memo_ui
                .animation
                .as_ref()
                .is_some_and(|anim| anim.closing);
        if animate_open {
            self.start_memo_animation(hwnd, false)?;
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(hwnd);
        }
        if self.memo_ui.animation.is_none() {
            self.reposition_memo()?;
            self.layout_memo_controls()?;
            self.focus_memo_add();
        }
        self.ensure_ui_timer();
        self.invalidate();
        Ok(())
    }

    pub(super) fn build_memo(&mut self, hwnd: HWND, day: &DayData) -> Result<()> {
        self.memo_ui.loading = true;
        self.memo_ui.note = day.note.clone();
        self.memo_ui.last_saved_note = day.note.clone();
        self.memo_ui.color = day.color.clone();
        self.memo_ui.holiday = day.holiday.clone();
        self.memo_ui.note_expanded = !day.note.is_empty();
        self.memo_ui.scroll_y = 0.0;
        self.memo_ui.scroll_max = 0.0;
        self.memo_ui.save_error = None;
        self.memo_todos = day.todos.clone();
        let scale = self.dpi;
        let mut result = Ok(());
        for (id, multiline, initial, cue) in [
            (NOTE_EDIT, true, day.note.clone(), "写下想记住的事…"),
            (
                ADD_EDIT,
                false,
                self.memo_ui
                    .drafts
                    .get(&day.date)
                    .cloned()
                    .unwrap_or_default(),
                "添加新待办，回车添加…",
            ),
        ] {
            let edit = if let Some(edit) = self.controls.get(&id).copied() {
                edit
            } else {
                let edit = borderless_edit(
                    hwnd,
                    "",
                    id,
                    (0, 0, 1, 1),
                    multiline,
                    scale,
                    if multiline { 12.0 } else { 13.0 },
                );
                if edit.is_invalid() {
                    result = Err(anyhow!("创建备忘输入框失败"));
                    break;
                }
                unsafe {
                    if !SetWindowSubclass(
                        edit,
                        Some(memo_edit_subclass),
                        id as usize,
                        hwnd.0 as usize,
                    )
                    .as_bool()
                    {
                        let _ = DestroyWindow(edit);
                        result = Err(anyhow!("初始化备忘输入框失败"));
                        break;
                    }
                }
                self.controls.insert(id, edit);
                edit
            };
            unsafe {
                let _ = ShowWindow(edit, SW_HIDE);
            }
            set_text(edit, &initial);
            set_edit_cue(edit, cue);
        }
        self.memo_ui.loading = false;
        self.memo_dirty = false;
        result?;
        if self.memo_ui.animation.is_none() {
            self.layout_memo_controls()?;
        }
        Ok(())
    }

    fn invalidate_memo_and_calendar(&self) {
        for kind in [MEMO, CAL] {
            if let Some(hwnd) = self.window(kind) {
                self.invalidate_hwnd(hwnd);
            }
        }
    }

    pub(super) fn save_memo(&mut self) -> Result<()> {
        self.save_memo_impl(false)
    }

    /// Lifecycle boundaries flush live EDIT text even if EN_CHANGE was missed.
    pub(super) fn flush_memo(&mut self) -> Result<()> {
        self.save_memo_impl(true)
    }

    fn save_memo_impl(&mut self, force: bool) -> Result<()> {
        if self.memo_ui.loading {
            return Ok(());
        }
        let Some(date) = self.memo_date else {
            return Ok(());
        };
        if let Some(edit) = self.controls.get(&NOTE_EDIT) {
            self.memo_ui.note = text(*edit);
        }
        self.memo_dirty = self.memo_ui.note != self.memo_ui.last_saved_note;
        if !should_persist_note(
            self.memo_ui.loading,
            &self.memo_ui.note,
            &self.memo_ui.last_saved_note,
            self.ime,
            force,
        ) {
            // Keep dirty text during IME composition; focus/lifecycle paths flush it.
            return Ok(());
        }
        if let Err(error) = self.store.set_note(date, &self.memo_ui.note) {
            self.memo_ui.save_error = Some(format!("{error:#}"));
            self.memo_dirty = true;
            self.invalidate_memo_and_calendar();
            return Err(error.context("保存随记失败，已保留未保存内容"));
        }
        self.memo_ui.last_saved_note = self.memo_ui.note.clone();
        self.memo_dirty = false;
        self.memo_ui.save_error = None;
        if let Some(hwnd) = self.window(MEMO) {
            unsafe {
                let _ = KillTimer(Some(hwnd), SAVE_TIMER);
            }
        }
        self.invalidate_memo_and_calendar();
        Ok(())
    }

    pub(super) fn memo_action(&mut self, action: MemoAction) -> Result<()> {
        let result = self.memo_action_impl(action);
        match &result {
            Err(error) => self.memo_ui.save_error = Some(format!("{error:#}")),
            Ok(()) if !self.memo_dirty => self.memo_ui.save_error = None,
            _ => {}
        }
        self.invalidate_memo_and_calendar();
        result
    }

    fn memo_action_impl(&mut self, action: MemoAction) -> Result<()> {
        let Some(date) = self.memo_date else {
            return Ok(());
        };
        match action {
            MemoAction::Pin => {
                self.memo_pinned = !self.memo_pinned;
            }
            MemoAction::Close => {
                self.open_memo(None)?;
            }
            MemoAction::Color(index) => {
                let Some(value) = PALETTE.get(index) else {
                    return Ok(());
                };
                let next = if self
                    .memo_ui
                    .color
                    .as_deref()
                    .is_some_and(|old| old.eq_ignore_ascii_case(value))
                {
                    None
                } else {
                    Some((*value).to_owned())
                };
                self.store
                    .set_color(date, next.as_deref())
                    .context("保存日期颜色失败")?;
                self.memo_ui.color = next;
            }
            MemoAction::CustomColor => {
                let Some(hwnd) = self.window(MEMO) else {
                    return Ok(());
                };
                self.memo_ui.modal_open = true;
                let picked = pick_color(hwnd, self.memo_ui.color.as_deref().unwrap_or(PALETTE[5]));
                self.memo_ui.modal_open = false;
                self.memo_ui.last_date_switch = Some(Instant::now());
                unsafe {
                    let _ = SetForegroundWindow(hwnd);
                }
                if let Some(value) = picked {
                    self.store
                        .set_color(date, Some(&value))
                        .context("保存自定义日期颜色失败")?;
                    self.memo_ui.color = Some(value);
                }
            }
            MemoAction::ToggleTodo(id) => {
                if let Some(index) = self.memo_todos.iter().position(|todo| todo.id == id) {
                    let mut todo = self.memo_todos[index].clone();
                    todo.is_done = !todo.is_done;
                    self.store.update_todo(&todo).context("保存待办状态失败")?;
                    self.memo_todos[index] = todo;
                }
            }
            MemoAction::DeleteTodo(id) => {
                self.store.delete_todo(id).context("删除待办失败")?;
                self.memo_todos.retain(|todo| todo.id != id);
                self.memo_ui.scroll_y = self.memo_ui.scroll_y.min(
                    (self.memo_todos.len() as f32 * ROW_H - self.memo_ui.scroll_viewport.height())
                        .max(0.0),
                );
            }
            MemoAction::AddTodo => {
                if self.ime {
                    return Ok(());
                }
                let Some(edit) = self.controls.get(&ADD_EDIT).copied() else {
                    return Ok(());
                };
                let draft = text(edit);
                let value = draft.trim();
                if value.is_empty() {
                    return Ok(());
                }
                let todo = self
                    .store
                    .add_todo(date, value)
                    .context("添加待办失败，输入内容已保留")?;
                self.memo_todos.push(todo);
                self.memo_ui.loading = true;
                set_text(edit, "");
                self.memo_ui.loading = false;
                self.memo_ui.drafts.remove(&date);
                self.memo_ui.scroll_y = (self.memo_todos.len() as f32 * ROW_H
                    - self.memo_ui.scroll_viewport.height())
                .max(0.0);
                self.memo_ui.scrollbar_interaction = Some(Instant::now());
                self.ensure_ui_timer();
                unsafe {
                    let _ = SetFocus(Some(edit));
                }
            }
            MemoAction::ToggleNote => {
                if self.ime {
                    return Ok(());
                }
                if let Some(edit) = self.controls.get(&NOTE_EDIT) {
                    self.memo_ui.note = text(*edit);
                }
                if self.memo_ui.note_expanded {
                    self.flush_memo()?;
                }
                self.memo_ui.note_expanded = !self.memo_ui.note_expanded;
                self.layout_memo_controls()?;
                if !self.memo_ui.note_expanded {
                    self.focus_memo_add();
                } else if let Some(edit) = self.controls.get(&NOTE_EDIT) {
                    unsafe {
                        let _ = SetFocus(Some(*edit));
                    }
                }
            }
        }
        self.invalidate_memo_and_calendar();
        Ok(())
    }

    pub(super) fn memo_edit(&mut self, id: u32, notification: u32) -> Result<()> {
        if self.memo_ui.loading {
            return Ok(());
        }
        match id {
            ADD_COMMAND => self.memo_action(MemoAction::AddTodo)?,
            CLOSE_COMMAND => {
                if !self.ime {
                    self.open_memo(None)?;
                }
            }
            NOTE_EDIT if notification == EN_CHANGE => {
                if let Some(edit) = self.controls.get(&NOTE_EDIT) {
                    self.memo_ui.note = text(*edit);
                }
                self.memo_dirty = true;
                if let Some(hwnd) = self.window(MEMO) {
                    unsafe {
                        SetTimer(Some(hwnd), SAVE_TIMER, 300, None);
                    }
                }
            }
            NOTE_EDIT | ADD_EDIT if notification == EN_KILLFOCUS => {
                self.ime = false;
                if id == NOTE_EDIT {
                    self.flush_memo()?;
                }
                unsafe {
                    let _ = PostMessageW(Some(self.controller), WM_APP + 13, WPARAM(0), LPARAM(0));
                }
            }
            ADD_EDIT if notification == EN_CHANGE => {
                if let (Some(date), Some(edit)) = (self.memo_date, self.controls.get(&ADD_EDIT)) {
                    self.memo_ui.drafts.insert(date, text(*edit));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn memo_wheel(&mut self, delta: f32) -> Result<()> {
        if self.memo_ui.animation.is_some() {
            return Ok(());
        }
        if !delta.is_finite() {
            return Ok(());
        }
        self.memo_ui.scroll_y =
            (self.memo_ui.scroll_y - delta / 120.0 * 54.0).clamp(0.0, self.memo_ui.scroll_max);
        self.memo_ui.scrollbar_interaction = Some(Instant::now());
        self.ensure_ui_timer();
        if let Some(hwnd) = self.window(MEMO) {
            self.invalidate_hwnd(hwnd);
        }
        Ok(())
    }

    pub(super) fn memo_tick(&mut self) -> Result<bool> {
        let now = Instant::now();
        let mut active = false;
        if let Some(anim) = &self.memo_ui.animation {
            let elapsed = now.duration_since(anim.started).as_secs_f32();
            let t = (elapsed / EXPAND_SECONDS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let height = anim.from + (anim.to - anim.from) * eased;
            let closing = anim.closing;
            let anchor = anim.anchor;
            if let Some(hwnd) = self.window(MEMO) {
                let target = host::Rect {
                    bottom: anchor.top + (height * self.dpi).round() as i32,
                    ..anchor
                };
                self.reposition_pane(hwnd, target)?;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if t >= 1.0 {
                    self.memo_ui.animation = None;
                    if closing {
                        self.destroy_memo();
                    } else {
                        self.layout_memo_controls()?;
                        if self.memo_ui.focus_after_animation {
                            self.focus_memo_add();
                        }
                    }
                } else {
                    active = true;
                }
            } else {
                self.memo_ui.animation = None;
            }
        }
        for (stamp, kind) in [
            (self.memo_ui.scrollbar_interaction, MEMO),
            (self.memo_ui.year_scrollbar_interaction, CAL),
        ] {
            if stamp.is_some_and(|stamp| now.duration_since(stamp).as_secs_f32() < 1.27) {
                active = true;
                if let Some(hwnd) = self.window(kind) {
                    self.invalidate_hwnd(hwnd);
                }
            }
        }
        if let Some(switched) = self.memo_ui.last_date_switch {
            if switched.elapsed().as_millis() <= 190 {
                active = true;
            } else {
                self.memo_ui.last_date_switch = None;
                if let Some(hwnd) = self.window(MEMO)
                    && self.memo_can_autoclose(hwnd)
                {
                    self.open_memo(None)?;
                    active = true;
                }
            }
        }
        Ok(active)
    }

    pub(super) fn layout_memo_controls(&mut self) -> Result<()> {
        let Some(hwnd) = self.window(MEMO) else {
            return Ok(());
        };
        let pixels = client(hwnd);
        let scale = self.dpi;
        let w = pixels.right as f32 / scale;
        let h = pixels.bottom as f32 / scale;
        let layout = MemoLayout::new(w, h, self.memo_ui.note_expanded);
        let animating = self.memo_ui.animation.is_some();
        for (id, r, visible) in [
            (
                NOTE_EDIT,
                layout.note_edit,
                self.memo_ui.note_expanded && !animating,
            ),
            (ADD_EDIT, layout.add_edit, !animating),
        ] {
            if let Some(edit) = self.controls.get(&id) {
                unsafe {
                    SetWindowPos(
                        *edit,
                        None,
                        (r.left * scale).round() as i32,
                        (r.top * scale).round() as i32,
                        (r.width() * scale).round().max(1.0) as i32,
                        (r.height() * scale).round().max(1.0) as i32,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )?;
                    let _ = ShowWindow(*edit, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                    if visible {
                        let _ = InvalidateRect(Some(*edit), None, true);
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn reposition_memo(&mut self) -> Result<()> {
        let Some(hwnd) = self.window(MEMO) else {
            return Ok(());
        };
        if self.memo_ui.animation.is_some() {
            return Ok(());
        }
        let target = self.memo_target_rect(390.0)?;
        self.reposition_pane(hwnd, target)?;
        self.layout_memo_controls()?;
        Ok(())
    }

    fn memo_target_rect(&self, target_h: f32) -> Result<host::Rect> {
        let cal = self.window(CAL).context("日历窗口尚未就绪")?;
        let mut cal_pixels = RECT::default();
        unsafe {
            GetWindowRect(cal, &mut cal_pixels)?;
        }
        let scale = self.dpi;
        let pad = layout::CARD_SHADOW_PAD;
        let work = self.monitor.work_rect;
        let work_dips = rect(
            work.left as f32 / scale,
            work.top as f32 / scale,
            work.right as f32 / scale,
            work.bottom as f32 / scale,
        );
        let cal_dips = rect(
            cal_pixels.left as f32 / scale + pad,
            cal_pixels.top as f32 / scale + pad,
            cal_pixels.right as f32 / scale - pad,
            cal_pixels.bottom as f32 / scale - pad,
        );
        let target = layout::compute_memo_rect(cal_dips, work_dips, target_h);
        Ok(host::Rect {
            left: (target.left * scale).round() as i32,
            top: (target.top * scale).round() as i32,
            right: (target.right * scale).round() as i32,
            bottom: (target.bottom * scale).round() as i32,
        })
    }

    fn start_memo_animation(&mut self, hwnd: HWND, closing: bool) -> Result<()> {
        for id in [NOTE_EDIT, ADD_EDIT] {
            if let Some(edit) = self.controls.get(&id) {
                unsafe {
                    let _ = ShowWindow(*edit, SW_HIDE);
                }
            }
        }
        let current_h = (client(hwnd).bottom as f32 / self.dpi).max(1.0);
        let anchor = if closing {
            let mut current = RECT::default();
            unsafe {
                GetWindowRect(hwnd, &mut current)?;
            }
            host::Rect::from(current)
        } else {
            self.memo_target_rect(390.0)?
        };
        let target_h = (anchor.height() as f32 / self.dpi).max(1.0);
        let from = if closing || self.memo_ui.animation.is_some() {
            current_h
        } else {
            54.0_f32.min(target_h)
        };
        self.memo_ui.animation = Some(MemoAnimation {
            started: Instant::now(),
            from,
            to: if closing {
                54.0_f32.min(current_h)
            } else {
                target_h
            },
            closing,
            anchor,
        });
        let first = host::Rect {
            bottom: anchor.top + (from * self.dpi).round() as i32,
            ..anchor
        };
        self.reposition_pane(hwnd, first)?;
        self.ensure_ui_timer();
        self.invalidate();
        Ok(())
    }

    fn focus_memo_add(&mut self) {
        self.memo_ui.focus_after_animation = false;
        if let Some(edit) = self.controls.get(&ADD_EDIT) {
            unsafe {
                let _ = SetFocus(Some(*edit));
            }
        }
    }

    fn destroy_memo(&mut self) {
        let Some(hwnd) = self.window(MEMO) else {
            return;
        };
        let _ = self.flush_memo();
        if let Some(i) = self.pane_index(hwnd) {
            self.panes.remove(i);
        }
        self.controls.remove(&NOTE_EDIT);
        self.controls.remove(&ADD_EDIT);
        self.memo_ui.loading = true;
        unsafe {
            let _ = KillTimer(Some(hwnd), SAVE_TIMER);
            let _ = DestroyWindow(hwnd);
        }
        self.memo_ui.loading = false;
        self.memo_date = None;
        self.pending_date = None;
        self.memo_pinned = false;
        self.memo_todos.clear();
        self.memo_ui.last_date_switch = None;
        self.memo_ui.note.clear();
        self.memo_ui.last_saved_note.clear();
        self.ime = false;
        self.memo_ui.color = None;
        self.memo_ui.animation = None;
        self.memo_ui.save_error = None;
        self.memo_dirty = false;
        self.invalidate();
    }

    pub(super) fn memo_can_autoclose(&self, hwnd: HWND) -> bool {
        if self.window(MEMO) != Some(hwnd)
            || self.memo_pinned
            || self.memo_ui.modal_open
            || self.ime
            || self.memo_ui.save_error.is_some()
            || self
                .memo_ui
                .last_date_switch
                .is_some_and(|time| time.elapsed().as_millis() < 180)
            || self
                .memo_ui
                .animation
                .as_ref()
                .is_some_and(|anim| anim.closing)
        {
            return false;
        }
        unsafe {
            let foreground = GetForegroundWindow();
            foreground != hwnd && !IsChild(hwnd, foreground).as_bool()
        }
    }
}

fn should_persist_note(
    loading: bool,
    current: &str,
    last_saved: &str,
    ime: bool,
    force: bool,
) -> bool {
    !loading && current != last_saved && (!ime || force)
}

fn memo_intersection(a: R, b: R) -> Option<R> {
    let r = rect(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    );
    (r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

unsafe extern "system" fn memo_edit_subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    subclass_id: usize,
    memo_hwnd: usize,
) -> LRESULT {
    unsafe {
        let parent = HWND(memo_hwnd as *mut _);
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(memo_edit_subclass), subclass_id);
        }
        if msg == WM_KILLFOCUS {
            // Let EDIT/IME finish its focus transition before the queued flush.
            let result = DefSubclassProc(hwnd, msg, w, l);
            APP.with(|slot| {
                let app = slot.get();
                if !app.is_null() {
                    (*app).ime = false;
                    let _ =
                        PostMessageW(Some((*app).controller), WM_APP + 13, WPARAM(0), LPARAM(0));
                }
            });
            return result;
        }
        if msg == WM_IME_STARTCOMPOSITION {
            APP.with(|slot| {
                let app = slot.get();
                if !app.is_null() {
                    (*app).ime = true;
                }
            });
        }
        if msg == WM_IME_ENDCOMPOSITION {
            let result = DefSubclassProc(hwnd, msg, w, l);
            APP.with(|slot| {
                let app = slot.get();
                if !app.is_null() {
                    (*app).ime = false;
                    (*app).memo_ui.ime_enter_guard = Some(Instant::now());
                    (*app).ensure_ui_timer();
                    let _ =
                        PostMessageW(Some((*app).controller), WM_APP + 13, WPARAM(0), LPARAM(0));
                }
            });
            return result;
        }
        let composing = APP.with(|slot| {
            let app = slot.get();
            !app.is_null() && (*app).ime
        });
        let confirming_ime = APP.with(|slot| {
            let app = slot.get();
            !app.is_null()
                && (*app)
                    .memo_ui
                    .ime_enter_guard
                    .is_some_and(|time| time.elapsed().as_millis() < 100)
        });
        if msg == WM_KEYDOWN && !composing {
            if w.0 == VK_ESCAPE.0 as usize {
                let _ = PostMessageW(
                    Some(parent),
                    WM_COMMAND,
                    WPARAM(CLOSE_COMMAND as usize),
                    LPARAM(0),
                );
                return LRESULT(0);
            }
            if w.0 == VK_RETURN.0 as usize
                && !confirming_ime
                && (subclass_id == ADD_EDIT as usize || GetKeyState(VK_CONTROL.0 as i32) < 0)
            {
                let _ = PostMessageW(
                    Some(parent),
                    WM_COMMAND,
                    WPARAM(ADD_COMMAND as usize),
                    LPARAM(0),
                );
                return LRESULT(0);
            }
        }
        if msg == WM_CHAR && !composing && w.0 == 27 {
            return LRESULT(0);
        }
        if msg == WM_CHAR
            && !composing
            && (w.0 == 13 || (w.0 == 10 && GetKeyState(VK_CONTROL.0 as i32) < 0))
            && (subclass_id == ADD_EDIT as usize || GetKeyState(VK_CONTROL.0 as i32) < 0)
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

    struct TestDirectory(PathBuf);
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn note_save_decision_preserves_ime_and_lifecycle_flushes() {
        assert!(!should_persist_note(true, "新随记", "", false, true));
        assert!(!should_persist_note(
            false,
            "已有随记",
            "已有随记",
            false,
            true
        ));
        assert!(should_persist_note(false, "新随记", "", false, false));
        assert!(!should_persist_note(false, "正在输入", "", true, false));
        assert!(should_persist_note(false, "已提交中文", "", true, true));
        assert!(should_persist_note(false, "", "原有内容", false, false));
    }

    #[test]
    fn hidden_note_edit_roundtrips_chinese_multiline_to_store() -> Result<()> {
        // A system-class parent has no app/tray dependency or EN_CHANGE handler:
        // this also exercises reading the live EDIT text when notification is missed.
        let parent = HiddenWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Memo persistence regression"),
                WS_POPUP,
                0,
                0,
                400,
                240,
                None,
                None,
                None,
                None,
            )?
        });
        let edit = borderless_edit(parent.0, "", NOTE_EDIT, (8, 8, 360, 180), true, 1.5, 12.0);
        assert!(!edit.is_invalid());
        let directory = TestDirectory(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target")
                .join(format!(
                    "memo-persistence-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_nanos()
                )),
        );
        let path = directory.0.join("notes.db");
        let store = Store::open(&path)?;
        let date = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let mut last_saved = String::new();
        for (draft, ime, force) in [
            ("第一行：中文随记\r\n第二行：测试 😀", false, false),
            ("更新后的随记\r\n输入法确认后关闭", true, true),
            ("", false, true),
        ] {
            set_text(edit, draft);
            let current = text(edit);
            assert_eq!(current, draft);
            assert!(should_persist_note(
                false,
                &current,
                &last_saved,
                ime,
                force
            ));
            store.set_note(date, &current)?;
            assert_eq!(store.day(date)?.note, draft);
            // Reopening the database must observe the committed note as well.
            let reopened = Store::open(&path)?;
            assert_eq!(reopened.day(date)?.note, draft);
            last_saved = current;
        }
        Ok(())
    }
}
