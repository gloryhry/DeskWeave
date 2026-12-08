use super::*;
use windows::Win32::UI::{
    Controls::EM_SETSEL,
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
};

const NOTE_EDIT: u32 = 30001;
const ADD_EDIT: u32 = 30002;
const ADD_COMMAND: u32 = 30003;
const CLOSE_COMMAND: u32 = 30004;
const INLINE_TODO_EDIT: u32 = 30005;
const INLINE_COMMIT: u32 = 30006;
const INLINE_CANCEL: u32 = 30007;
const SAVE_TIMER: usize = 2;
const EXPAND_SECONDS: f32 = 0.150;
const ROW_MIN_H: f32 = 34.0;
const ADD_MIN_H: f32 = 36.0;
const ADD_MAX_H: f32 = 112.0;
const ADD_BOTTOM_MARGIN: f32 = 18.0;
const NOTE_HEADER_H: f32 = 20.0;
const NOTE_HEADER_TO_FRAME_GAP: f32 = 4.0;
const NOTE_TO_ADD_GAP: f32 = 10.0;
const NOTE_COLLAPSED_TO_ADD_GAP: f32 = 8.0;
const NOTE_FRAME_PAD_X: f32 = 8.0;
const NOTE_FRAME_PAD_Y: f32 = 6.0;
const NOTE_FRAME_MIN_H: f32 = 32.0;
const NOTE_FRAME_MAX_H: f32 = 96.0;
const MEMO_MIN_W: f32 = 240.0;
const MEMO_MIN_H: f32 = 260.0;
const MEMO_MAX_W: f32 = 900.0;
const MEMO_MAX_H: f32 = 960.0;
const RESIZE_EDGE: f32 = 6.0;
const FESTIVAL_GAP: f32 = 8.0;
const FESTIVAL_MIN_W: f32 = 24.0;

fn memo_title_style() -> TextStyle {
    TextStyle {
        size: 20.0,
        weight: FontWeight::SemiBold,
        valign: VAlign::Center,
        ..Default::default()
    }
}

fn memo_festival_style() -> TextStyle {
    TextStyle {
        size: 13.0,
        weight: FontWeight::Medium,
        valign: VAlign::Center,
        ..Default::default()
    }
}

fn festival_suffix_rect(left: f32, title_width: f32, limit: f32) -> Option<R> {
    let x = left + title_width + FESTIVAL_GAP;
    (limit - x >= FESTIVAL_MIN_W).then_some(rect(x, 14.0, limit, 43.0))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MemoAction {
    Pin,
    Close,
    Color(usize),
    CustomColor,
    ToggleTodo(i64),
    EditTodo(i64),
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

struct InlineTodoEdit {
    id: i64,
    original: String,
    draft: String,
    generation: usize,
}

#[derive(Clone, Copy)]
struct MemoDrag {
    hwnd: HWND,
    start: (f32, f32),
    origin: R,
    edge: Option<layout::ResizeEdge>,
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
    add_height: f32,
    inline_measured: f32,
    row_offsets: Vec<f32>,
    row_heights: Vec<f32>,
    total_h: f32,
    inline_edit: Option<InlineTodoEdit>,
    inline_generation: usize,
    drag: Option<MemoDrag>,
    dragged_position: Option<(f32, f32)>,
}

#[derive(Clone, Copy)]
struct MemoLayout {
    left: f32,
    right: f32,
    colors_y: f32,
    todo_title_y: f32,
    todos: R,
    note_header: R,
    note_frame: R,
    note_edit: R,
    add_frame: R,
    add_edit: R,
}

impl MemoLayout {
    fn new(w: f32, h: f32, note_expanded: bool, add_height: f32) -> Self {
        let left = 20.0_f32.min((w / 9.0).max(14.0));
        let right = (w - left).max(left + 1.0);
        // Reserve the top chrome, note header and footer, while allowing the
        // native input to grow even at the minimum memo window height.
        let add_height = add_height
            .clamp(ADD_MIN_H, ADD_MAX_H)
            .min((h - 197.0).max(ADD_MIN_H));
        let add_bottom = (h - ADD_BOTTOM_MARGIN).max(188.0);
        let add_frame = rect(left, add_bottom - add_height, right, add_bottom);
        let note_frame_h = if note_expanded {
            let available = add_frame.top - 219.0;
            if available >= NOTE_FRAME_MIN_H {
                available.min(NOTE_FRAME_MAX_H)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let (note_header, note_frame, note_edit) = if note_frame_h > 0.0 {
            let note_frame = rect(
                left,
                add_frame.top - NOTE_TO_ADD_GAP - note_frame_h,
                right,
                add_frame.top - NOTE_TO_ADD_GAP,
            );
            let note_edit = rect(
                note_frame.left + NOTE_FRAME_PAD_X,
                note_frame.top + NOTE_FRAME_PAD_Y,
                note_frame.right - NOTE_FRAME_PAD_X,
                note_frame.bottom - NOTE_FRAME_PAD_Y,
            );
            let header_bottom = note_frame.top - NOTE_HEADER_TO_FRAME_GAP;
            (
                rect(left, header_bottom - NOTE_HEADER_H, right, header_bottom),
                note_frame,
                note_edit,
            )
        } else {
            let top = add_frame.top - NOTE_COLLAPSED_TO_ADD_GAP;
            let note_frame = rect(left, top, right, top);
            (
                rect(left, top - NOTE_HEADER_H, right, top),
                note_frame,
                note_frame,
            )
        };
        let todo_title_y = 117.0;
        let todo_bottom = (note_header.top - 6.0).max(145.0);
        Self {
            left,
            right,
            colors_y: 85.0,
            todo_title_y,
            todos: rect(left - 4.0, 145.0, right + 4.0, todo_bottom),
            note_header,
            note_frame,
            note_edit,
            add_frame,
            add_edit: rect(
                add_frame.left + 30.0,
                add_frame.top + 7.0,
                add_frame.right - 8.0,
                add_frame.bottom - 7.0,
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
        let layout = MemoLayout::new(w, h, self.memo_ui.note_expanded, self.memo_ui.add_height);
        c.push_clip(rect(0.0, 0.0, w, h));
        let title = format!("{}月{}日", date.month(), date.day());
        let title_limit = layout.right - 66.0;
        c.text_styled(
            &title,
            rect(layout.left, 14.0, title_limit, 43.0),
            memo_title_style(),
            theme.ink,
        );
        if self.config.show_festivals {
            let festivals = CalendarService::festivals(date);
            if !festivals.is_empty()
                && let Some(bounds) = festival_suffix_rect(
                    layout.left,
                    c.measure_text_width(&title, memo_title_style()),
                    title_limit,
                )
            {
                c.text_styled(
                    &festivals.join(" · "),
                    bounds,
                    memo_festival_style(),
                    theme.weekend_text,
                );
            }
        }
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
        self.update_memo_rows(layout);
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
            let row_h = self.memo_ui.row_heights[n];
            let y = layout.todos.top + self.memo_ui.row_offsets[n] - self.memo_ui.scroll_y;
            let row = rect(layout.todos.left, y, layout.todos.right, y + row_h - 1.0);
            if row.bottom <= layout.todos.top || row.top >= layout.todos.bottom {
                continue;
            }
            let editing = self
                .memo_ui
                .inline_edit
                .as_ref()
                .is_some_and(|edit| edit.id == todo.id);
            let toggle = MemoAction::ToggleTodo(todo.id);
            let edit = MemoAction::EditTodo(todo.id);
            let delete = MemoAction::DeleteTodo(todo.id);
            let mouse = self.panes[i].mouse;
            let hovered =
                contains(row, mouse.0, mouse.1) && contains(layout.todos, mouse.0, mouse.1);
            if hovered || editing {
                c.round_rect(row, 6.0, theme.hover_fill);
            }
            let checkbox = rect(layout.left - 4.0, y + 5.0, layout.left + 20.0, y + 29.0);
            widgets::draw_checkbox(
                c,
                &theme,
                checkbox,
                todo.is_done,
                if editing {
                    WidgetState::default()
                } else {
                    self.memo_state(i, &toggle)
                },
            );
            let text_r = rect(
                layout.left + 28.0,
                y + 7.0,
                layout.right - 56.0,
                y + row_h - 7.0,
            );
            if editing {
                c.round_rect(text_r, 4.0, theme.settings_card_bg);
                c.stroke_round_rect(text_r, 4.0, 1.0, theme.accent);
            } else {
                c.text_styled(
                    &todo.content,
                    text_r,
                    TextStyle {
                        size: 13.0,
                        wrap: true,
                        strikethrough: todo.is_done,
                        ..Default::default()
                    },
                    if todo.is_done {
                        theme.dimmed
                    } else {
                        theme.ink
                    },
                );
                let edit_r = rect(layout.right - 52.0, y + 5.0, layout.right - 28.0, y + 29.0);
                let delete_r = rect(layout.right - 24.0, y + 5.0, layout.right, y + 29.0);
                for (button_r, glyph, action) in [
                    (edit_r, Glyph::Pencil, edit),
                    (delete_r, Glyph::Trash, delete),
                ] {
                    if hovered || self.memo_state(i, &action).focused {
                        widgets::draw_button(
                            c,
                            &theme,
                            button_r,
                            "",
                            Some(glyph),
                            ButtonKind::Ghost,
                            self.memo_state(i, &action),
                        );
                    }
                    if let Some(hit) = memo_intersection(button_r, layout.todos) {
                        self.memo_hit(i, hit, action);
                    }
                }
                if let Some(hit) = memo_intersection(
                    rect(row.left, row.top, edit_r.left, row.bottom),
                    layout.todos,
                ) {
                    self.memo_hit(i, hit, toggle);
                }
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
            self.memo_ui.total_h,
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
        if self.memo_ui.note_expanded && layout.note_frame.height() >= NOTE_FRAME_MIN_H {
            c.round_rect(layout.note_frame, 8.0, theme.settings_card_bg);
            c.stroke_round_rect(layout.note_frame, 8.0, 1.0, theme.divider);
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
        c.text_styled(
            "Enter 添加 · Shift+Enter 换行",
            rect(
                layout.left,
                layout.add_frame.bottom + 2.0,
                layout.right,
                layout.add_frame.bottom + 14.0,
            ),
            TextStyle {
                size: 9.0,
                align: TextAlign::Right,
                ..Default::default()
            },
            theme.dimmed,
        );
        if self.memo_ui.animation.is_some() {
            if self.memo_ui.note_expanded && layout.note_frame.height() >= NOTE_FRAME_MIN_H {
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

    fn update_memo_rows(&mut self, layout: MemoLayout) {
        let width = (layout.right - layout.left - 84.0).max(1.0);
        self.memo_ui.row_heights.clear();
        for todo in &self.memo_todos {
            let inline = self
                .memo_ui
                .inline_edit
                .as_ref()
                .filter(|edit| edit.id == todo.id);
            let content = inline.map_or(todo.content.as_str(), |edit| edit.draft.as_str());
            let measured =
                deskweave_render::measure_wrapped_text_height(content, width, todo_text_style());
            let height = if inline.is_some() {
                let measured = measured.max(self.memo_ui.inline_measured);
                todo_row_height(measured).min(layout.todos.height().max(ROW_MIN_H))
            } else {
                todo_row_height(measured)
            };
            self.memo_ui.row_heights.push(height);
        }
        let (offsets, total_h) = cumulative_row_offsets(&self.memo_ui.row_heights);
        self.memo_ui.row_offsets = offsets;
        self.memo_ui.total_h = total_h;
        self.memo_ui.scroll_viewport = layout.todos;
        self.memo_ui.scroll_max = (total_h - layout.todos.height()).max(0.0);
        self.memo_ui.scroll_y = self.memo_ui.scroll_y.clamp(0.0, self.memo_ui.scroll_max);
    }

    fn start_inline_todo_edit(&mut self, id: i64) -> Result<()> {
        if self.ime || self.memo_ui.animation.is_some() {
            return Ok(());
        }
        let Some(todo) = self.memo_todos.iter().find(|todo| todo.id == id).cloned() else {
            return Ok(());
        };
        let Some(hwnd) = self.window(MEMO) else {
            return Ok(());
        };
        self.cancel_inline_todo_edit();
        let edit = if let Some(edit) = self.controls.get(&INLINE_TODO_EDIT).copied() {
            edit
        } else {
            let edit = borderless_multiline_edit(
                hwnd,
                "",
                INLINE_TODO_EDIT,
                (0, 0, 1, 1),
                false,
                self.dpi,
                13.0,
            );
            if edit.is_invalid() {
                return Err(anyhow!("创建待办编辑框失败"));
            }
            unsafe {
                if !SetWindowSubclass(
                    edit,
                    Some(memo_edit_subclass),
                    INLINE_TODO_EDIT as usize,
                    hwnd.0 as usize,
                )
                .as_bool()
                {
                    let _ = DestroyWindow(edit);
                    return Err(anyhow!("初始化待办编辑框失败"));
                }
            }
            self.controls.insert(INLINE_TODO_EDIT, edit);
            edit
        };
        self.memo_ui.inline_generation = (self.memo_ui.inline_generation % 65535) + 1;
        self.memo_ui.inline_edit = Some(InlineTodoEdit {
            id,
            original: todo.content.clone(),
            draft: todo.content.clone(),
            generation: self.memo_ui.inline_generation,
        });
        self.memo_ui.loading = true;
        set_text(edit, &todo.content);
        self.memo_ui.loading = false;
        self.layout_memo_controls()?;
        if let Some(index) = self.memo_todos.iter().position(|todo| todo.id == id) {
            let top = self.memo_ui.row_offsets[index];
            let bottom = top + self.memo_ui.row_heights[index];
            let viewport_h = self.memo_ui.scroll_viewport.height();
            if top < self.memo_ui.scroll_y {
                self.memo_ui.scroll_y = top;
            } else if bottom > self.memo_ui.scroll_y + viewport_h {
                self.memo_ui.scroll_y = (bottom - viewport_h).max(0.0);
            }
            self.memo_ui.scroll_y = self.memo_ui.scroll_y.min(self.memo_ui.scroll_max);
        }
        self.layout_memo_controls()?;
        unsafe {
            let _ = SetFocus(Some(edit));
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        Ok(())
    }

    fn cancel_inline_todo_edit(&mut self) {
        self.memo_ui.inline_measured = 0.0;
        // Clear state before hiding the child: EN_KILLFOCUS can reenter us.
        if self.memo_ui.inline_edit.take().is_some() {
            self.ime = false;
            if let Some(edit) = self.controls.get(&INLINE_TODO_EDIT) {
                unsafe {
                    let _ = ShowWindow(*edit, SW_HIDE);
                }
            }
        }
    }

    fn commit_inline_todo_edit(&mut self) -> Result<()> {
        let Some(inline) = self.memo_ui.inline_edit.as_ref() else {
            return Ok(());
        };
        let id = inline.id;
        let draft = self
            .controls
            .get(&INLINE_TODO_EDIT)
            .map(|edit| text(*edit))
            .unwrap_or_else(|| inline.draft.clone());
        let decision = inline_edit_decision(true, self.ime, &draft, &inline.original);
        match decision {
            InlineEditDecision::Save(content) => {
                if let Some(index) = self.memo_todos.iter().position(|todo| todo.id == id) {
                    let mut todo = self.memo_todos[index].clone();
                    todo.content = content;
                    self.store
                        .update_todo(&todo)
                        .context("保存待办内容失败，编辑内容已保留")?;
                    self.memo_todos[index] = todo;
                }
            }
            InlineEditDecision::KeepEditing => return Ok(()),
            InlineEditDecision::Cancel | InlineEditDecision::Unchanged => {}
        }
        self.cancel_inline_todo_edit();
        self.layout_memo_controls()?;
        self.focus_memo_add();
        Ok(())
    }

    pub(super) fn memo_escape(&mut self) -> Result<()> {
        if self.ime
            || self
                .memo_ui
                .ime_enter_guard
                .is_some_and(|time| time.elapsed().as_millis() < 100)
        {
            return Ok(());
        }
        if self.memo_ui.inline_edit.is_some() {
            self.cancel_inline_todo_edit();
            self.layout_memo_controls()?;
            self.focus_memo_add();
            self.invalidate_memo_and_calendar();
            Ok(())
        } else {
            self.open_memo(None)
        }
    }

    pub(super) fn open_memo(&mut self, date: Option<NaiveDate>) -> Result<()> {
        if self.memo_ui.modal_open {
            return Ok(());
        }
        // A focus-lost edit cannot keep a stale IME flag blocking lifecycle saves.
        if self.ime {
            let focus = unsafe { GetFocus() };
            let editing = [NOTE_EDIT, ADD_EDIT, INLINE_TODO_EDIT]
                .iter()
                .any(|id| self.controls.get(id) == Some(&focus));
            if editing {
                self.pending_date = Some(date);
                return Ok(());
            }
            self.ime = false;
        }
        self.cancel_inline_todo_edit();
        self.cancel_memo_drag();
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
            let target = self.memo_target_rect()?;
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
        self.cancel_inline_todo_edit();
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
        for (id, initial, cue) in [
            (NOTE_EDIT, day.note.clone(), "写下想记住的事…"),
            (
                ADD_EDIT,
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
                let edit = borderless_multiline_edit(
                    hwnd,
                    "",
                    id,
                    (0, 0, 1, 1),
                    id == NOTE_EDIT,
                    scale,
                    if id == NOTE_EDIT { 12.0 } else { 13.0 },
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
                if self
                    .memo_ui
                    .inline_edit
                    .as_ref()
                    .is_some_and(|edit| edit.id == id)
                {
                    return Ok(());
                }
                if let Some(index) = self.memo_todos.iter().position(|todo| todo.id == id) {
                    let mut todo = self.memo_todos[index].clone();
                    todo.is_done = !todo.is_done;
                    self.store.update_todo(&todo).context("保存待办状态失败")?;
                    self.memo_todos[index] = todo;
                }
            }
            MemoAction::EditTodo(id) => {
                self.start_inline_todo_edit(id)?;
            }
            MemoAction::DeleteTodo(id) => {
                self.store.delete_todo(id).context("删除待办失败")?;
                if self
                    .memo_ui
                    .inline_edit
                    .as_ref()
                    .is_some_and(|edit| edit.id == id)
                {
                    self.cancel_inline_todo_edit();
                }
                self.memo_todos.retain(|todo| todo.id != id);
                self.layout_memo_controls()?;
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
                self.layout_memo_controls()?;
                self.memo_ui.scroll_y = self.memo_ui.scroll_max;
                self.layout_memo_controls()?;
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
            CLOSE_COMMAND => self.memo_escape()?,
            INLINE_COMMIT => {
                if let Err(error) = self.commit_inline_todo_edit() {
                    self.memo_ui.save_error = Some(format!("{error:#}"));
                    self.invalidate_memo_and_calendar();
                    return Err(error);
                }
                self.invalidate_memo_and_calendar();
            }
            INLINE_CANCEL => {
                // A queued blur from an old edit must not cancel a newer one.
                if self
                    .memo_ui
                    .inline_edit
                    .as_ref()
                    .is_some_and(|edit| edit.generation == notification as usize)
                {
                    self.cancel_inline_todo_edit();
                    self.layout_memo_controls()?;
                    self.invalidate_memo_and_calendar();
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
            NOTE_EDIT | ADD_EDIT | INLINE_TODO_EDIT if notification == EN_KILLFOCUS => {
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
                self.layout_memo_controls()?;
                self.invalidate_memo_and_calendar();
            }
            INLINE_TODO_EDIT if notification == EN_CHANGE => {
                if let (Some(inline), Some(edit)) = (
                    self.memo_ui.inline_edit.as_mut(),
                    self.controls.get(&INLINE_TODO_EDIT),
                ) {
                    inline.draft = text(*edit);
                }
                self.layout_memo_controls()?;
                self.invalidate_memo_and_calendar();
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn memo_dragging(&self) -> bool {
        self.memo_ui.drag.is_some()
    }

    pub(super) fn memo_cursor(&self, hwnd: HWND, x: f32, y: f32) -> CursorKind {
        if let Some(drag) = self.memo_ui.drag {
            return drag.edge.map_or(CursorKind::Move, memo_resize_cursor);
        }
        if self.window(MEMO) != Some(hwnd) || self.memo_ui.animation.is_some() {
            return CursorKind::Arrow;
        }
        let pixels = client(hwnd);
        let w = pixels.right as f32 / self.dpi;
        let h = pixels.bottom as f32 / self.dpi;
        if let Some(edge) = memo_resize_edge(w, h, x, y) {
            return memo_resize_cursor(edge);
        }
        if self.pane_index(hwnd).is_some_and(|i| {
            self.panes[i]
                .hits
                .iter()
                .any(|hit| contains(hit.rect, x, y))
        }) {
            return CursorKind::Hand;
        }
        if memo_title_draggable(w, h, x, y) {
            CursorKind::Move
        } else {
            CursorKind::Arrow
        }
    }

    /// Returns true only for a consumed move/resize gesture, never dispatching
    /// normal memo clicks (the caller owns that path).
    pub(super) fn memo_down(&mut self, hwnd: HWND, x: f32, y: f32) -> Result<bool> {
        if self.window(MEMO) != Some(hwnd)
            || self.memo_ui.animation.is_some()
            || self.memo_ui.modal_open
            || self.ime
        {
            return Ok(false);
        }
        let pixels = client(hwnd);
        let w = pixels.right as f32 / self.dpi;
        let h = pixels.bottom as f32 / self.dpi;
        let edge = memo_resize_edge(w, h, x, y);
        let title = memo_title_draggable(w, h, x, y)
            && !self.pane_index(hwnd).is_some_and(|i| {
                self.panes[i]
                    .hits
                    .iter()
                    .any(|hit| contains(hit.rect, x, y))
            });
        if edge.is_none() && !title {
            return Ok(false);
        }
        self.cancel_inline_todo_edit();
        let mut pixels = RECT::default();
        let mut point = POINT::default();
        unsafe {
            GetWindowRect(hwnd, &mut pixels)?;
            GetCursorPos(&mut point)?;
        }
        let scale = self.dpi;
        self.memo_ui.drag = Some(MemoDrag {
            hwnd,
            start: (point.x as f32 / scale, point.y as f32 / scale),
            origin: rect(
                pixels.left as f32 / scale,
                pixels.top as f32 / scale,
                pixels.right as f32 / scale,
                pixels.bottom as f32 / scale,
            ),
            edge,
        });
        unsafe {
            let _ = SetFocus(Some(hwnd));
            SetCapture(hwnd);
        }
        self.memo_ui.last_date_switch = None;
        self.layout_memo_controls()?;
        self.invalidate_hwnd(hwnd);
        Ok(true)
    }

    pub(super) fn memo_move(&mut self, hwnd: HWND) -> Result<()> {
        let Some(drag) = self.memo_ui.drag.filter(|drag| drag.hwnd == hwnd) else {
            return Ok(());
        };
        let mut point = POINT::default();
        unsafe {
            GetCursorPos(&mut point)?;
        }
        let dx = point.x as f32 / self.dpi - drag.start.0;
        let dy = point.y as f32 / self.dpi - drag.start.1;
        let target = memo_drag_rect(drag.origin, drag.edge, dx, dy, self.memo_work_rect());
        self.reposition_pane(hwnd, self.memo_pixels(target))?;
        self.layout_memo_controls()?;
        self.invalidate_hwnd(hwnd);
        Ok(())
    }

    pub(super) fn memo_up(&mut self, hwnd: HWND) -> Result<()> {
        if !self.memo_ui.drag.is_some_and(|drag| drag.hwnd == hwnd) {
            return Ok(());
        }
        self.memo_move(hwnd)?;
        self.memo_ui.drag = None;
        unsafe {
            let _ = ReleaseCapture();
        }
        let mut pixels = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut pixels)?;
        }
        let bounds = rect(
            pixels.left as f32 / self.dpi,
            pixels.top as f32 / self.dpi,
            pixels.right as f32 / self.dpi,
            pixels.bottom as f32 / self.dpi,
        );
        self.memo_ui.dragged_position = Some((bounds.left, bounds.top));
        self.config.memo_width = Some(bounds.width());
        self.config.memo_height = Some(bounds.height());
        self.config
            .save(&self.paths)
            .context("保存备忘窗口尺寸失败")?;
        self.memo_ui.last_date_switch = Some(Instant::now());
        self.ensure_ui_timer();
        self.layout_memo_controls()?;
        self.invalidate_hwnd(hwnd);
        Ok(())
    }

    pub(super) fn cancel_memo_drag(&mut self) {
        if let Some(drag) = self.memo_ui.drag.take() {
            unsafe {
                let _ = ReleaseCapture();
            }
            let _ = self.reposition_pane(drag.hwnd, self.memo_pixels(drag.origin));
            let _ = self.layout_memo_controls();
            self.invalidate_hwnd(drag.hwnd);
        }
    }

    fn memo_work_rect(&self) -> R {
        let work = self.monitor.work_rect;
        rect(
            work.left as f32 / self.dpi,
            work.top as f32 / self.dpi,
            work.right as f32 / self.dpi,
            work.bottom as f32 / self.dpi,
        )
    }

    fn memo_pixels(&self, bounds: R) -> host::Rect {
        host::Rect {
            left: (bounds.left * self.dpi).round() as i32,
            top: (bounds.top * self.dpi).round() as i32,
            right: (bounds.right * self.dpi).round() as i32,
            bottom: (bounds.bottom * self.dpi).round() as i32,
        }
    }

    pub(super) fn memo_wheel(&mut self, delta: f32) -> Result<()> {
        if self.memo_ui.animation.is_some() {
            return Ok(());
        }
        if !delta.is_finite() {
            return Ok(());
        }
        self.cancel_inline_todo_edit();
        self.layout_memo_controls()?;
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
                        self.invalidate_hwnd(hwnd);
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
        let initial = MemoLayout::new(w, h, self.memo_ui.note_expanded, ADD_MIN_H);
        let (draft, edit_measured) = if let Some(edit) = self.controls.get(&ADD_EDIT).copied() {
            set_edit_vscroll(edit, false);
            let target_w = (initial.add_edit.width() * scale).round().max(1.0) as i32;
            let min_h = (initial.add_edit.height() * scale).round().max(1.0) as i32;
            let current = client(edit);
            if current.right != target_w || current.bottom < min_h {
                unsafe {
                    let _ = SetWindowPos(
                        edit,
                        None,
                        0,
                        0,
                        target_w,
                        current.bottom.max(min_h),
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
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
            (String::new(), 0.0)
        };
        let dw_measured = if draft.is_empty() {
            0.0
        } else {
            deskweave_render::measure_wrapped_text_height(
                &draft,
                initial.add_edit.width().max(1.0),
                todo_text_style(),
            )
        };
        let add_measured = dw_measured.max(edit_measured);
        self.memo_ui.add_height = add_input_height(add_measured);
        let layout = MemoLayout::new(w, h, self.memo_ui.note_expanded, self.memo_ui.add_height);
        if let (Some(inline), Some(edit)) = (
            self.memo_ui.inline_edit.as_ref(),
            self.controls.get(&INLINE_TODO_EDIT).copied(),
        ) {
            set_edit_vscroll(edit, false);
            let target_w = ((layout.right - layout.left - 84.0).max(1.0) * scale)
                .round()
                .max(1.0) as i32;
            let min_h = ((ROW_MIN_H - 14.0) * scale).round().max(1.0) as i32;
            let current = client(edit);
            if current.right != target_w || current.bottom < min_h {
                unsafe {
                    let _ = SetWindowPos(
                        edit,
                        None,
                        0,
                        0,
                        target_w,
                        current.bottom.max(min_h),
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            self.memo_ui.inline_measured = if inline.draft.is_empty() {
                0.0
            } else {
                measure_edit_content_height(edit, scale)
            };
        } else {
            self.memo_ui.inline_measured = 0.0;
        }
        self.update_memo_rows(layout);
        let mut inline_rect = rect(0.0, 0.0, 1.0, 1.0);
        let mut inline_visible = false;
        let mut inline_overflow = false;
        if let Some(inline) = &self.memo_ui.inline_edit
            && let Some(index) = self.memo_todos.iter().position(|todo| todo.id == inline.id)
        {
            let top = self.memo_ui.row_offsets[index];
            let bottom = top + self.memo_ui.row_heights[index];
            let viewport_h = layout.todos.height();
            if top < self.memo_ui.scroll_y {
                self.memo_ui.scroll_y = top;
            } else if bottom > self.memo_ui.scroll_y + viewport_h {
                self.memo_ui.scroll_y = (bottom - viewport_h).max(0.0);
            }
            self.memo_ui.scroll_y = self.memo_ui.scroll_y.min(self.memo_ui.scroll_max);
            let y = layout.todos.top + top - self.memo_ui.scroll_y;
            let content_rect = rect(
                layout.left + 28.0,
                y + 7.0,
                layout.right - 56.0,
                y + self.memo_ui.row_heights[index] - 7.0,
            );
            if let Some(clipped) = memo_intersection(content_rect, layout.todos) {
                inline_rect = clipped;
                inline_visible = clipped.height() >= 13.0;
                let dw = if inline.draft.is_empty() {
                    0.0
                } else {
                    deskweave_render::measure_wrapped_text_height(
                        &inline.draft,
                        clipped.width().max(1.0),
                        todo_text_style(),
                    )
                };
                inline_overflow = dw.max(self.memo_ui.inline_measured) > clipped.height() + 1.0;
            }
        }
        let animating = self.memo_ui.animation.is_some();
        let add_overflow = add_measured > layout.add_edit.height() + 1.0;
        for (id, r, visible) in [
            (
                NOTE_EDIT,
                layout.note_edit,
                self.memo_ui.note_expanded
                    && layout.note_frame.height() >= NOTE_FRAME_MIN_H
                    && !animating,
            ),
            (ADD_EDIT, layout.add_edit, !animating),
            (INLINE_TODO_EDIT, inline_rect, inline_visible && !animating),
        ] {
            if let Some(edit) = self.controls.get(&id) {
                if id == ADD_EDIT {
                    set_edit_vscroll(*edit, add_overflow);
                } else if id == INLINE_TODO_EDIT {
                    set_edit_vscroll(*edit, inline_overflow);
                }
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
                    if (id == ADD_EDIT && !add_overflow)
                        || (id == INLINE_TODO_EDIT && !inline_overflow)
                    {
                        sync_edit_scroll_top(*edit);
                    }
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
        if self.memo_ui.animation.is_some() || self.memo_dragging() {
            return Ok(());
        }
        let target = self.memo_target_rect()?;
        self.reposition_pane(hwnd, target)?;
        self.layout_memo_controls()?;
        Ok(())
    }

    fn memo_target_rect(&self) -> Result<host::Rect> {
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
        let occupied_below = if self.year_view {
            None
        } else {
            let zones = self.zones();
            let bounds = if self.countdown_ui.expanded {
                zones.countdown_expanded
            } else {
                zones.countdown_collapsed
            };
            Some(rect(
                bounds.left + work_dips.left,
                bounds.top + work_dips.top,
                bounds.right + work_dips.left,
                bounds.bottom + work_dips.top,
            ))
        };
        let target_w = self
            .config
            .memo_width
            .unwrap_or(cal_dips.width())
            .clamp(MEMO_MIN_W, MEMO_MAX_W);
        let target_h = self
            .config
            .memo_height
            .unwrap_or(390.0)
            .clamp(MEMO_MIN_H, MEMO_MAX_H);
        let target =
            layout::compute_memo_rect(cal_dips, occupied_below, work_dips, target_w, target_h);
        let target = if let Some((left, top)) = self.memo_ui.dragged_position {
            clamp_memo_rect(
                rect(left, top, left + target.width(), top + target.height()),
                work_dips,
            )
        } else {
            target
        };
        Ok(host::Rect {
            left: (target.left * scale).round() as i32,
            top: (target.top * scale).round() as i32,
            right: (target.right * scale).round() as i32,
            bottom: (target.bottom * scale).round() as i32,
        })
    }

    fn start_memo_animation(&mut self, hwnd: HWND, closing: bool) -> Result<()> {
        self.cancel_inline_todo_edit();
        for id in [NOTE_EDIT, ADD_EDIT, INLINE_TODO_EDIT] {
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
            self.memo_target_rect()?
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
        self.controls.remove(&INLINE_TODO_EDIT);
        self.memo_ui.inline_edit = None;
        self.memo_ui.inline_measured = 0.0;
        self.cancel_memo_drag();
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
        self.memo_ui.dragged_position = None;
        self.memo_ui.row_offsets.clear();
        self.memo_ui.row_heights.clear();
        self.memo_ui.total_h = 0.0;
        self.memo_ui.add_height = ADD_MIN_H;
        self.memo_dirty = false;
        self.invalidate();
    }

    pub(super) fn memo_can_autoclose(&self, hwnd: HWND) -> bool {
        if self.window(MEMO) != Some(hwnd)
            || self.memo_pinned
            || self.memo_ui.modal_open
            || self.memo_dragging()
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

fn todo_text_style() -> TextStyle {
    TextStyle {
        size: 13.0,
        wrap: true,
        ..Default::default()
    }
}

fn todo_row_height(measured: f32) -> f32 {
    (measured.max(0.0) + 14.0).max(ROW_MIN_H)
}

fn add_input_height(measured: f32) -> f32 {
    (measured.max(0.0) + 14.0).clamp(ADD_MIN_H, ADD_MAX_H)
}

fn cumulative_row_offsets(heights: &[f32]) -> (Vec<f32>, f32) {
    let mut total_h = 0.0;
    let offsets = heights
        .iter()
        .map(|height| {
            let offset = total_h;
            total_h += *height;
            offset
        })
        .collect();
    (offsets, total_h)
}

#[derive(Debug, PartialEq)]
enum InlineEditDecision {
    Cancel,
    KeepEditing,
    Unchanged,
    Save(String),
}

fn inline_edit_decision(
    commit: bool,
    ime: bool,
    current: &str,
    original: &str,
) -> InlineEditDecision {
    if !commit {
        return InlineEditDecision::Cancel;
    }
    if ime {
        return InlineEditDecision::KeepEditing;
    }
    let normalized = current.replace("\r\n", "\n").replace('\r', "\n");
    let value = normalized.trim();
    if value.is_empty() {
        return InlineEditDecision::KeepEditing;
    }
    if value == original.replace("\r\n", "\n").replace('\r', "\n").trim() {
        InlineEditDecision::Unchanged
    } else {
        InlineEditDecision::Save(value.to_owned())
    }
}

fn memo_resize_edge(w: f32, h: f32, x: f32, y: f32) -> Option<layout::ResizeEdge> {
    layout::hit_resize_edge(x, y, w, h, RESIZE_EDGE, false)
}

fn memo_resize_cursor(edge: layout::ResizeEdge) -> CursorKind {
    use layout::ResizeEdge::*;
    match edge {
        N | S => CursorKind::SizeNS,
        E | W => CursorKind::SizeWE,
        NW | SE => CursorKind::SizeNWSE,
        NE | SW => CursorKind::SizeNESW,
    }
}

fn memo_title_draggable(w: f32, h: f32, x: f32, y: f32) -> bool {
    let right = w - 20.0_f32.min((w / 9.0).max(14.0));
    x >= RESIZE_EDGE
        && x < w - RESIZE_EDGE
        && y >= RESIZE_EDGE
        && y < 68.0_f32.min(h - RESIZE_EDGE)
        && !((15.0..43.0).contains(&y) && (right - 60.0..right).contains(&x))
}

fn clamp_memo_rect(bounds: R, work: R) -> R {
    let available_w = work.width().max(1.0);
    let available_h = work.height().max(1.0);
    let width = bounds
        .width()
        .clamp(MEMO_MIN_W.min(available_w), MEMO_MAX_W.min(available_w));
    let height = bounds
        .height()
        .clamp(MEMO_MIN_H.min(available_h), MEMO_MAX_H.min(available_h));
    let left = bounds
        .left
        .clamp(work.left, (work.right - width).max(work.left));
    let top = bounds
        .top
        .clamp(work.top, (work.bottom - height).max(work.top));
    rect(left, top, left + width, top + height)
}

fn memo_drag_rect(origin: R, edge: Option<layout::ResizeEdge>, dx: f32, dy: f32, work: R) -> R {
    let origin = clamp_memo_rect(origin, work);
    let dx = if dx.is_finite() { dx } else { 0.0 };
    let dy = if dy.is_finite() { dy } else { 0.0 };
    let Some(edge) = edge else {
        return clamp_memo_rect(
            rect(
                origin.left + dx,
                origin.top + dy,
                origin.right + dx,
                origin.bottom + dy,
            ),
            work,
        );
    };
    use layout::ResizeEdge::*;
    let min_w = MEMO_MIN_W.min(work.width().max(1.0));
    let min_h = MEMO_MIN_H.min(work.height().max(1.0));
    let max_w = MEMO_MAX_W.min(work.width().max(1.0));
    let max_h = MEMO_MAX_H.min(work.height().max(1.0));
    let mut result = origin;
    if matches!(edge, W | NW | SW) {
        result.left =
            (origin.left + dx).clamp(work.left.max(origin.right - max_w), origin.right - min_w);
    }
    if matches!(edge, E | NE | SE) {
        result.right =
            (origin.right + dx).clamp(origin.left + min_w, work.right.min(origin.left + max_w));
    }
    if matches!(edge, N | NE | NW) {
        result.top =
            (origin.top + dy).clamp(work.top.max(origin.bottom - max_h), origin.bottom - min_h);
    }
    if matches!(edge, S | SE | SW) {
        result.bottom =
            (origin.bottom + dy).clamp(origin.top + min_h, work.bottom.min(origin.top + max_h));
    }
    result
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
                    if subclass_id == INLINE_TODO_EDIT as usize
                        && let Some(edit) = &(*app).memo_ui.inline_edit
                    {
                        // Defer cancellation until native focus dispatch has
                        // unwound; the generation ignores stale blur events.
                        let _ = PostMessageW(
                            Some(parent),
                            WM_COMMAND,
                            WPARAM(INLINE_CANCEL as usize | (edit.generation << 16)),
                            LPARAM(0),
                        );
                    }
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
        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
        let control = GetKeyState(VK_CONTROL.0 as i32) < 0;
        let submit_edit =
            subclass_id == ADD_EDIT as usize || subclass_id == INLINE_TODO_EDIT as usize;
        if msg == WM_KEYDOWN && !composing {
            if w.0 == VK_ESCAPE.0 as usize {
                if !confirming_ime {
                    let _ = PostMessageW(
                        Some(parent),
                        WM_COMMAND,
                        WPARAM(CLOSE_COMMAND as usize),
                        LPARAM(0),
                    );
                }
                return LRESULT(0);
            }
            if w.0 == VK_RETURN.0 as usize && ((submit_edit && !shift) || (!submit_edit && control))
            {
                if !confirming_ime {
                    let command = if subclass_id == INLINE_TODO_EDIT as usize {
                        INLINE_COMMIT
                    } else {
                        ADD_COMMAND
                    };
                    let _ = PostMessageW(
                        Some(parent),
                        WM_COMMAND,
                        WPARAM(command as usize),
                        LPARAM(0),
                    );
                }
                return LRESULT(0);
            }
        }
        if msg == WM_CHAR && !composing && w.0 == 27 {
            return LRESULT(0);
        }
        if msg == WM_CHAR
            && !composing
            && (w.0 == 13 || w.0 == 10)
            && ((submit_edit && !shift) || (!submit_edit && control))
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
    fn festival_suffix_follows_title_and_stops_before_buttons() {
        assert_eq!(
            festival_suffix_rect(20.0, 80.0, 274.0),
            Some(rect(108.0, 14.0, 274.0, 43.0))
        );
        assert_eq!(festival_suffix_rect(20.0, 230.0, 274.0), None);
    }

    #[test]
    fn single_line_title_width_is_measured() -> Result<()> {
        let _ole = hr(host::OleApartment::initialize())?;
        let short = deskweave_render::measure_text_width("1月1日", memo_title_style());
        let long = deskweave_render::measure_text_width("12月24日", memo_title_style());
        assert!(short > 0.0);
        assert!(long > short);
        assert_eq!(
            deskweave_render::measure_text_width("", memo_title_style()),
            0.0
        );
        Ok(())
    }

    #[test]
    fn wrapped_todos_and_inputs_use_measured_heights() -> Result<()> {
        let _ole = hr(host::OleApartment::initialize())?;
        let short =
            deskweave_render::measure_wrapped_text_height("短待办", 100.0, todo_text_style());
        let multiline = deskweave_render::measure_wrapped_text_height(
            "第一行\n第二行\n第三行",
            100.0,
            todo_text_style(),
        );
        let wrapped = deskweave_render::measure_wrapped_text_height(
            "中文长待办在窄窗口中应当自动换行而不是被单行截断",
            65.0,
            todo_text_style(),
        );
        assert!(multiline > short);
        assert!(wrapped > short);
        let heights = [
            todo_row_height(short),
            todo_row_height(multiline),
            todo_row_height(wrapped),
        ];
        let (offsets, total_h) = cumulative_row_offsets(&heights);
        assert_eq!(offsets, vec![0.0, heights[0], heights[0] + heights[1]]);
        assert_eq!(total_h, heights.iter().sum::<f32>());
        assert_eq!(todo_row_height(0.0), ROW_MIN_H);
        assert_eq!(todo_row_height(80.0), 94.0);
        assert_eq!(add_input_height(0.0), ADD_MIN_H);
        assert_eq!(add_input_height(500.0), ADD_MAX_H);
        assert!(add_input_height(multiline) > ADD_MIN_H);
        Ok(())
    }

    #[test]
    fn inline_editor_only_persists_confirmed_nonempty_changes() {
        assert_eq!(
            inline_edit_decision(false, false, "改过的草稿", "原待办"),
            InlineEditDecision::Cancel
        );
        assert_eq!(
            inline_edit_decision(false, true, "输入中的草稿", "原待办"),
            InlineEditDecision::Cancel
        );
        assert_eq!(
            inline_edit_decision(true, true, "中文组合输入", "原待办"),
            InlineEditDecision::KeepEditing
        );
        assert_eq!(
            inline_edit_decision(true, false, " \r\n ", "原待办"),
            InlineEditDecision::KeepEditing
        );
        assert_eq!(
            inline_edit_decision(true, false, "原待办\r\n第二行", "原待办\n第二行"),
            InlineEditDecision::Unchanged
        );
        assert_eq!(
            inline_edit_decision(true, false, " 修改后\r\n第二行 ", "原待办"),
            InlineEditDecision::Save("修改后\n第二行".into())
        );
    }

    #[test]
    fn memo_resize_all_edges_is_bounded_and_keeps_opposite_edges() {
        use layout::ResizeEdge::*;
        let work = rect(-1600.0, -100.0, 0.0, 1000.0);
        let origin = rect(-1000.0, 100.0, -600.0, 600.0);
        for edge in [N, S, E, W, NE, NW, SE, SW] {
            for (dx, dy) in [(-10000.0, -10000.0), (10000.0, 10000.0)] {
                let resized = memo_drag_rect(origin, Some(edge), dx, dy, work);
                assert!(resized.width() >= MEMO_MIN_W && resized.width() <= MEMO_MAX_W);
                assert!(resized.height() >= MEMO_MIN_H && resized.height() <= MEMO_MAX_H);
                assert!(resized.left >= work.left && resized.right <= work.right);
                assert!(resized.top >= work.top && resized.bottom <= work.bottom);
                if matches!(edge, W | NW | SW) {
                    assert_eq!(resized.right, origin.right);
                }
                if matches!(edge, E | NE | SE) {
                    assert_eq!(resized.left, origin.left);
                }
                if matches!(edge, N | NE | NW) {
                    assert_eq!(resized.bottom, origin.bottom);
                }
                if matches!(edge, S | SE | SW) {
                    assert_eq!(resized.top, origin.top);
                }
            }
        }
        let moved = memo_drag_rect(origin, None, -10000.0, 10000.0, work);
        assert_eq!(moved.width(), origin.width());
        assert_eq!(moved.height(), origin.height());
        assert_eq!(moved.left, work.left);
        assert_eq!(moved.bottom, work.bottom);
        let tiny_work = rect(-10.0, -20.0, 190.0, 180.0);
        assert_eq!(clamp_memo_rect(origin, tiny_work), tiny_work);
        assert_eq!(
            memo_drag_rect(origin, None, f32::NAN, f32::INFINITY, work),
            origin
        );
    }

    #[test]
    fn memo_layout_separates_footer_and_title_actions() {
        for (w, h) in [
            (240.0, 260.0),
            (340.0, 320.0),
            (440.0, 390.0),
            (900.0, 960.0),
        ] {
            for expanded in [false, true] {
                for input_h in [36.0, 60.0, 88.0, 112.0] {
                    let layout = MemoLayout::new(w, h, expanded, input_h);
                    assert!(
                        layout.add_frame.height() >= ADD_MIN_H
                            && layout.add_frame.height() <= ADD_MAX_H
                    );
                    assert!(layout.todos.bottom <= layout.note_header.top);
                    assert_eq!(layout.note_header.left, layout.add_frame.left);
                    assert_eq!(layout.note_header.right, layout.add_frame.right);
                    if layout.note_frame.height() > 0.0 {
                        assert_eq!(layout.note_frame.left, layout.add_frame.left);
                        assert_eq!(layout.note_frame.right, layout.add_frame.right);
                        assert!(
                            layout.note_header.bottom + NOTE_HEADER_TO_FRAME_GAP
                                <= layout.note_frame.top + 0.001
                        );
                        assert!(
                            layout.note_frame.bottom + NOTE_TO_ADD_GAP
                                <= layout.add_frame.top + 0.001
                        );
                        assert!(layout.note_edit.left > layout.note_frame.left);
                        assert!(layout.note_edit.right < layout.note_frame.right);
                        assert!(layout.note_edit.top > layout.note_frame.top);
                        assert!(layout.note_edit.bottom < layout.note_frame.bottom);
                    } else {
                        assert_eq!(layout.note_edit.height(), 0.0);
                        assert!(
                            layout.note_header.bottom + NOTE_COLLAPSED_TO_ADD_GAP
                                <= layout.add_frame.top + 0.001
                        );
                    }
                    assert!(layout.add_frame.bottom + 14.0 <= h + 0.001);
                }
            }
        }
        assert!(MemoLayout::new(240.0, 260.0, true, 60.0).add_frame.height() >= 60.0);
        assert!(memo_title_draggable(440.0, 390.0, 130.0, 26.0));
        assert!(!memo_title_draggable(440.0, 390.0, 405.0, 26.0));
        assert!(!memo_title_draggable(440.0, 390.0, 100.0, 90.0));
        assert_eq!(
            memo_resize_edge(440.0, 390.0, 2.0, 2.0),
            Some(layout::ResizeEdge::NW)
        );
        assert_eq!(
            memo_resize_edge(440.0, 390.0, 438.0, 388.0),
            Some(layout::ResizeEdge::SE)
        );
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
    fn native_multiline_add_keeps_newlines_without_permanent_scrollbar() -> Result<()> {
        let parent = HiddenWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Memo input regression"),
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
        let edit =
            borderless_multiline_edit(parent.0, "", ADD_EDIT, (8, 8, 340, 48), false, 1.5, 13.0);
        assert!(!edit.is_invalid());
        let style = unsafe { GetWindowLongPtrW(edit, GWL_STYLE) } as u32;
        assert!(style & ES_MULTILINE as u32 != 0);
        assert!(style & ES_AUTOHSCROLL as u32 == 0);
        assert!(style & WS_VSCROLL.0 == 0);
        set_text(edit, "中文第一行\r\n第二行 😀");
        assert_eq!(text(edit), "中文第一行\r\n第二行 😀");
        Ok(())
    }

    #[test]
    fn native_edit_autoheight_tracks_wrapped_lines_and_resets_top_scroll() -> Result<()> {
        use windows::Win32::UI::Controls::{EM_GETFIRSTVISIBLELINE, EM_LINESCROLL};

        let parent = HiddenWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Memo autoheight regression"),
                WS_POPUP,
                0,
                0,
                400,
                300,
                None,
                None,
                None,
                None,
            )?
        });
        let scale = 1.5;
        let edit =
            borderless_multiline_edit(parent.0, "", ADD_EDIT, (0, 0, 220, 22), false, scale, 13.0);
        assert!(!edit.is_invalid());
        set_text(edit, "短待办");
        let short_h = measure_edit_content_height(edit, scale);
        assert_eq!(add_input_height(short_h), ADD_MIN_H);
        for draft in [
            "这是一段足够长的中文待办输入内容，在窄输入框中应当自动换行并增加高度".to_owned(),
            "1234567890".repeat(6),
            "第一行\r\n第二行\r\n第三行".to_owned(),
        ] {
            set_text(edit, &draft);
            let measured = measure_edit_content_height(edit, scale);
            let height = add_input_height(measured);
            assert!(
                measured > short_h,
                "draft={draft:?}, measured={measured}, short={short_h}"
            );
            assert!(height > ADD_MIN_H);
            if height < ADD_MAX_H {
                let layout = MemoLayout::new(340.0, 390.0, true, height);
                assert!(layout.add_edit.height() + 0.1 >= measured);
            }
        }
        set_text(edit, "第一行\r\n第二行\r\n第三行");
        let measured = measure_edit_content_height(edit, scale);
        unsafe {
            SendMessageW(edit, EM_LINESCROLL, Some(WPARAM(0)), Some(LPARAM(2)));
            assert!(SendMessageW(edit, EM_GETFIRSTVISIBLELINE, None, None).0 > 0);
            SetWindowPos(
                edit,
                None,
                0,
                0,
                client(edit).right,
                (measured * scale).ceil() as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
            sync_edit_scroll_top(edit);
            assert_eq!(SendMessageW(edit, EM_GETFIRSTVISIBLELINE, None, None).0, 0);
        }
        Ok(())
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
