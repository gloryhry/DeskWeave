use super::*;
use std::{cell::RefCell, collections::BTreeSet};
use windows::Win32::UI::{
    Controls::{EM_SETLIMITTEXT, EM_SETSEL},
    HiDpi::GetDpiForWindow,
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
};

mod calendar;
mod general;
mod partitions;
mod wallpaper;

const SIDEBAR: f32 = 216.0;
const CONTENT_TOP: f32 = 112.0;
const LABEL_EDIT: u32 = 6000;
const RENAME_EDIT: u32 = 6020;
const NEW_NAME_EDIT: u32 = 6021;
const BATCH_CONTENT_EDIT: u32 = 6030;
const BATCH_START_EDIT: u32 = 6031;
const BATCH_END_EDIT: u32 = 6032;
const EDIT_COMMIT: u32 = 0x10000;
const EDIT_CANCEL: u32 = 0x10001;
const VIDEO_QUALITY_MODES: [VideoQualityMode; 4] = [
    VideoQualityMode::EcoQuality,
    VideoQualityMode::EcoSmooth,
    VideoQualityMode::Balanced,
    VideoQualityMode::High,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SettingsSlider {
    Dim,
    Blur,
    Opacity,
    Ratio,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SettingsAction {
    Page(u32),
    FocusEdit(u32),
    ToggleBing,
    ToggleBingAuto,
    RefreshBing,
    BingImage(usize),
    BingPrevious,
    BingNext,
    LocalWallpaper,
    WallpaperTab(bool),
    VideoFilter(u32),
    VideoPreset(String),
    VideoDelete(String),
    VideoLocal,
    VideoLocalSelect(PathBuf),
    VideoLocalDelete(PathBuf),
    VideoPause,
    VideoAutoPause,
    VideoQuality(VideoQualityMode),
    VideoCancel,
    VideoRuntime,
    VideoClear,
    VideoClearConfirm,
    VideoGridPage(bool),
    SystemWallpaper,
    ScaleDropdown,
    Scale(u32),
    Slider(SettingsSlider),
    NewPartition,
    NewPartitionKind(u32),
    NewPartitionFolder,
    CreatePartition,
    CancelModal,
    Rename(i64),
    RenameSave,
    RenameCancel,
    DeleteConfirm(i64),
    DeletePartition(i64),
    DeleteCancel,
    TogglePartition(i64),
    ToggleLayoutLock,
    ResetLayout,
    Theme(u32),
    ToggleLunar,
    ToggleTerms,
    ToggleFestivals,
    ToggleWeekStart,
    SyncHolidays,
    ScheduleMode(u32),
    ScheduleRestWeekday(u8),
    ScheduleAltWeekday(u8),
    ScheduleAnchor(bool),
    ScheduleMonth(i32),
    ScheduleOverride(NaiveDate),
    ClearScheduleMonth,
    NewBatchRule,
    EditBatchRule(i64),
    BatchKind(u32),
    BatchMonth(i32),
    BatchDate(NaiveDate),
    BatchWeekday(u8),
    BatchMonthday(u8),
    SaveBatchRule,
    CancelBatchRule,
    DeleteBatchConfirm(i64),
    DeleteBatchRule(i64, bool),
    CancelBatchDelete,
    OpenLink(String),
    ToggleAutostart,
    ExportBackup,
    ImportBackup,
    RestoreBackup,
    CancelRestore,
    OpenDataFolder,
}

#[derive(Default)]
pub(super) struct SettingsUi {
    scroll: [f32; 4],
    max_scroll: [f32; 4],
    viewport: R,
    width: f32,
    height: f32,
    slider_rects: Vec<(SettingsSlider, R)>,
    focus_targets: Vec<(R, SettingsAction)>,
    active_slider: Option<SettingsSlider>,
    slider_dirty: bool,
    scale_open: bool,
    scale_dropdown_rect: R,
    wallpaper_video: Option<bool>,
    video_filter: u32,
    video_scroll: f32,
    video_grid: R,
    video_grid_max_scroll: f32,
    video_clear_confirm: bool,
    bing_scroll: f32,
    bing_strip: R,
    rename: Option<i64>,
    rename_text: String,
    delete_confirm: Option<i64>,
    new_partition: Option<NewPartition>,
    batch_rule: Option<BatchTodoModal>,
    batch_delete_confirm: Option<i64>,
    schedule_year: i32,
    schedule_month: u32,
    restore_path: Option<PathBuf>,
    modal_guard: bool,
    reconciling: bool,
    last_dpi: f32,
    edit_layouts: HashMap<u32, SettingsEditLayout>,
    pub(super) thumbnails_loading: bool,
}

#[derive(Default)]
struct NewPartition {
    name: String,
    folder: Option<PathBuf>,
    folder_kind: bool,
    error: String,
}

#[derive(Clone)]
struct BatchTodoModal {
    id: Option<i64>,
    content: String,
    kind: u32,
    dates: BTreeSet<NaiveDate>,
    weekdays: BTreeSet<u8>,
    monthdays: BTreeSet<u8>,
    start_date: String,
    end_date: String,
    year: i32,
    month: u32,
    error: String,
}

impl SettingsUi {
    fn modal_open(&self) -> bool {
        self.new_partition.is_some() || self.batch_rule.is_some()
    }

    pub(super) fn dragging(&self) -> bool {
        self.active_slider.is_some()
    }
}

struct SettingsButton<'a> {
    label: &'a str,
    icon: Option<Glyph>,
    kind: ButtonKind,
}

#[derive(Clone, Copy)]
struct SettingsEditLayout {
    hwnd: HWND,
    bounds: (i32, i32, i32, i32),
    visible: bool,
    enabled: bool,
}

struct EditSpec {
    id: u32,
    bounds: R,
    value: String,
    cue: &'static str,
    limit: usize,
    modal: bool,
}

thread_local! {
    static SETTINGS_IME: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

unsafe extern "system" fn settings_edit_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_IME_STARTCOMPOSITION => {
                SETTINGS_IME.with(|state| {
                    state.borrow_mut().insert(hwnd.0 as usize);
                });
            }
            WM_IME_ENDCOMPOSITION => {
                SETTINGS_IME.with(|state| {
                    state.borrow_mut().remove(&(hwnd.0 as usize));
                });
            }
            WM_KEYDOWN => {
                let composing =
                    SETTINGS_IME.with(|state| state.borrow().contains(&(hwnd.0 as usize)));
                if !composing && let Ok(parent) = GetParent(hwnd) {
                    if w.0 == VK_RETURN.0 as usize || w.0 == VK_ESCAPE.0 as usize {
                        let commit = usize::from(w.0 == VK_RETURN.0 as usize);
                        let _ = PostMessageW(
                            Some(parent),
                            WM_APP + 20,
                            WPARAM(id),
                            LPARAM(commit as isize),
                        );
                        return LRESULT(0);
                    }
                    if w.0 == VK_TAB.0 as usize {
                        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                        let _ =
                            PostMessageW(Some(parent), WM_APP + 21, w, LPARAM(isize::from(shift)));
                        return LRESULT(0);
                    }
                }
            }
            WM_CHAR if w.0 == 9 || w.0 == 13 || w.0 == 27 => {
                let composing =
                    SETTINGS_IME.with(|state| state.borrow().contains(&(hwnd.0 as usize)));
                if !composing {
                    return LRESULT(0);
                }
            }
            WM_NCDESTROY => {
                SETTINGS_IME.with(|state| {
                    state.borrow_mut().remove(&(hwnd.0 as usize));
                });
                let _ = RemoveWindowSubclass(hwnd, Some(settings_edit_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

fn settings_dpi(hwnd: HWND) -> f32 {
    (unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0).max(1.0)
}

fn label(c: &mut Canvas, text: &str, r: R, size: f32, weight: FontWeight, color: Color) {
    c.text_styled(
        text,
        r,
        TextStyle {
            size,
            weight,
            valign: VAlign::Center,
            ..Default::default()
        },
        color,
    );
}

fn wrapped(c: &mut Canvas, text: &str, r: R, size: f32, color: Color) {
    c.text_styled(
        text,
        r,
        TextStyle {
            size,
            wrap: true,
            ..Default::default()
        },
        color,
    );
}

fn card(c: &mut Canvas, theme: &Theme, r: R) {
    c.round_rect(r, 10.0, theme.settings_card_bg);
    c.stroke_round_rect(r, 10.0, 1.0, theme.settings_card_border);
}

fn divider(c: &mut Canvas, theme: &Theme, x: f32, y: f32, right: f32) {
    c.line(x, y, right, y, 1.0, theme.divider);
}

impl App {
    pub(super) fn open_settings(&mut self) -> Result<()> {
        if self.settings_ui.schedule_month == 0 {
            let today = Local::now().date_naive();
            self.settings_ui.schedule_year = today.year();
            self.settings_ui.schedule_month = today.month();
        }
        if let Some(hwnd) = self.window(SETTINGS) {
            self.build_settings()?;
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            return Ok(());
        }
        self.settings_ui.wallpaper_video =
            Some(self.config.wallpaper.source == WallpaperSource::Video);
        self.refresh_video_cache();
        self.reset_video_thumbnails();
        self.settings_page = self.settings_page.min(3);
        let work = self.monitor.work_rect;
        let dpi = self.dpi.max(1.0);
        let width = (860.0 * dpi).round() as i32;
        let height = (600.0 * dpi).round() as i32;
        let width = width.min(work.width());
        let height = height.min(work.height());
        let left = work.left + (work.width() - width) / 2;
        let top = work.top + (work.height() - height) / 2;
        let hwnd = self.new_pane(
            SETTINGS,
            "DeskWeave · 设置中心",
            host::Rect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            true,
        )?;
        let theme = self.theme();
        set_window_dark_titlebar(hwnd, theme.is_dark);
        set_window_rounded_corners(hwnd, true);
        self.build_settings()?;
        self.start_thumbnails();
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    pub(super) fn destroy_settings(&mut self) {
        if self.settings_ui.modal_guard {
            return;
        }
        if let Err(error) = self.save_settings_edits() {
            self.fault(error);
            return;
        }
        if self.settings_ui.dragging() || self.split_baseline.is_some() {
            let _ = self.settings_release();
        }
        let Some(hwnd) = self.window(SETTINGS) else {
            return;
        };
        self.settings_ui.reconciling = true;
        let ids: Vec<_> = self
            .controls
            .keys()
            .copied()
            .filter(|id| is_settings_edit(*id))
            .collect();
        for id in ids {
            if let Some(edit) = self.controls.remove(&id) {
                unsafe {
                    let _ = DestroyWindow(edit);
                }
            }
        }
        if let Some(index) = self.pane_index(hwnd) {
            self.panes.remove(index);
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        let loading = self.settings_ui.thumbnails_loading;
        self.settings_ui = SettingsUi {
            thumbnails_loading: loading,
            ..Default::default()
        };
    }

    pub(super) fn build_settings(&mut self) -> Result<()> {
        let Some(hwnd) = self.window(SETTINGS) else {
            return Ok(());
        };
        if self.settings_ui.reconciling {
            return Ok(());
        }
        let area = client(hwnd);
        let dpi = settings_dpi(hwnd);
        let dpi_changed = self.settings_ui.last_dpi != dpi;
        let width = area.right.max(0) as f32 / dpi;
        let height = area.bottom.max(0) as f32 / dpi;
        self.settings_ui.width = width;
        self.settings_ui.height = height;
        self.settings_ui.viewport = rect(
            SIDEBAR,
            CONTENT_TOP,
            width,
            (height - 44.0).max(CONTENT_TOP),
        );
        let page = self.settings_page.min(3) as usize;
        self.settings_ui.max_scroll[page] =
            (self.settings_content_height()? - self.settings_ui.viewport.height()).max(0.0);
        self.settings_ui.scroll[page] =
            self.settings_ui.scroll[page].min(self.settings_ui.max_scroll[page]);
        let mut specs = Vec::new();
        if self.settings_page == 2 && !self.settings_ui.modal_open() {
            specs.extend(self.calendar_edit_specs(width)?);
        }
        if self.settings_page == 1 && !self.settings_ui.modal_open() {
            specs.extend(self.partition_edit_specs(width)?);
        }
        if let Some(modal) = &self.settings_ui.new_partition {
            let r = modal_rect(width, height);
            specs.push(EditSpec {
                id: NEW_NAME_EDIT,
                bounds: rect(r.left + 32.0, r.top + 105.0, r.right - 32.0, r.top + 132.0),
                value: modal.name.clone(),
                cue: "例如：项目资料",
                limit: 100,
                modal: true,
            });
        }
        if self.settings_ui.batch_rule.is_some() {
            specs.extend(self.batch_edit_specs(width, height));
        }
        let wanted: HashSet<_> = specs.iter().map(|spec| spec.id).collect();
        self.settings_ui.reconciling = true;
        let obsolete: Vec<_> = self
            .controls
            .keys()
            .copied()
            .filter(|id| is_settings_edit(*id) && !wanted.contains(id))
            .collect();
        for id in obsolete {
            self.settings_ui.edit_layouts.remove(&id);
            if let Some(edit) = self.controls.remove(&id) {
                unsafe {
                    let _ = DestroyWindow(edit);
                }
            }
        }
        let viewport = self.settings_ui.viewport;
        for spec in specs {
            let visible = spec.modal
                || (spec.bounds.top >= viewport.top && spec.bounds.bottom <= viewport.bottom);
            let enabled = !self.settings_ui.modal_open() || spec.modal;
            let bounds = (
                (spec.bounds.left * dpi).round() as i32,
                (spec.bounds.top * dpi).round() as i32,
                (spec.bounds.width() * dpi).round() as i32,
                (spec.bounds.height() * dpi).round() as i32,
            );
            let (edit, created) = if let Some(existing) = self.controls.get(&spec.id).copied() {
                (existing, false)
            } else {
                let value =
                    borderless_edit(hwnd, &spec.value, spec.id, (0, 0, 10, 24), false, dpi, 13.0);
                if value.is_invalid() {
                    self.settings_ui.reconciling = false;
                    return Err(anyhow!("无法创建文字输入框"));
                }
                set_edit_cue(value, spec.cue);
                unsafe {
                    SendMessageW(value, EM_SETLIMITTEXT, Some(WPARAM(spec.limit)), None);
                    let _ = SetWindowSubclass(value, Some(settings_edit_proc), spec.id as usize, 0);
                }
                self.controls.insert(spec.id, value);
                (value, true)
            };
            let previous = self
                .settings_ui
                .edit_layouts
                .get(&spec.id)
                .copied()
                .filter(|layout| layout.hwnd == edit);
            unsafe {
                if created || dpi_changed {
                    // The parent presents its D2D frame before EDIT pixels are refreshed.
                    SendMessageW(
                        edit,
                        WM_SETFONT,
                        Some(WPARAM(ui_font_sized(dpi, 13.0).0 as usize)),
                        Some(LPARAM(0)),
                    );
                }
                if previous.is_none_or(|layout| layout.bounds != bounds) {
                    let positioned = SetWindowPos(
                        edit,
                        None,
                        bounds.0,
                        bounds.1,
                        bounds.2,
                        bounds.3,
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS,
                    );
                    if let Err(error) = positioned {
                        self.settings_ui.reconciling = false;
                        return Err(error.into());
                    }
                }
                let was_enabled = previous
                    .map_or_else(|| IsWindowEnabled(edit).as_bool(), |layout| layout.enabled);
                if was_enabled != enabled {
                    let _ = EnableWindow(edit, enabled);
                }
                let was_visible = previous.map_or_else(
                    || GetWindowLongPtrW(edit, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0,
                    |layout| layout.visible,
                );
                if was_visible != visible {
                    let _ = ShowWindow(edit, if visible { SW_SHOWNA } else { SW_HIDE });
                }
            }
            self.settings_ui.edit_layouts.insert(
                spec.id,
                SettingsEditLayout {
                    hwnd: edit,
                    bounds,
                    visible,
                    enabled,
                },
            );
        }
        self.settings_ui.last_dpi = dpi;
        self.settings_ui.reconciling = false;
        self.invalidate_hwnd(hwnd);
        Ok(())
    }

    pub(super) fn draw_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        width: f32,
        height: f32,
    ) -> Result<()> {
        let theme = self.theme();
        self.settings_ui.focus_targets.clear();
        c.clear(theme.settings_content_bg);
        c.fill_rect(rect(0.0, 0.0, SIDEBAR, height), theme.settings_sidebar_bg);
        divider(c, &theme, SIDEBAR, 0.0, SIDEBAR);
        c.line(SIDEBAR, 0.0, SIDEBAR, height, 1.0, theme.divider);
        label(
            c,
            "DeskWeave",
            rect(24.0, 26.0, 200.0, 58.0),
            21.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "设置中心",
            rect(25.0, 60.0, 199.0, 83.0),
            12.0,
            FontWeight::Regular,
            theme.muted,
        );
        let pages = [
            ("壁纸来源", Glyph::Image),
            ("分区管理", Glyph::Grid4),
            ("日历与节假日", Glyph::Calendar),
            ("常规与备份", Glyph::Settings),
        ];
        let modal_open = self.settings_ui.modal_open();
        for (page, (name, icon)) in pages.iter().enumerate() {
            let r = rect(
                12.0,
                116.0 + page as f32 * 48.0,
                SIDEBAR - 12.0,
                158.0 + page as f32 * 48.0,
            );
            let action = SettingsAction::Page(page as u32);
            widgets::draw_nav(
                c,
                &theme,
                r,
                name,
                *icon,
                self.settings_page == page as u32,
                self.settings_state(index, &action, modal_open),
            );
            if !modal_open {
                self.settings_hit(index, r, action);
            }
        }
        label(
            c,
            "DeskWeave",
            rect(24.0, height - 67.0, 193.0, height - 44.0),
            13.0,
            FontWeight::Medium,
            theme.muted,
        );
        label(
            c,
            env!("CARGO_PKG_VERSION"),
            rect(24.0, height - 44.0, 193.0, height - 24.0),
            11.0,
            FontWeight::Regular,
            theme.dimmed,
        );
        let page = self.settings_page.min(3) as usize;
        let titles = ["壁纸来源", "分区管理", "日历与节假日", "常规与备份"];
        let subtitles = [
            "为桌面挑选一幅风景，调整适合你的显示效果",
            "管理桌面分区，自由安排工作区的样子",
            "节假日、农历与标记，按你的习惯显示",
            "应用偏好与本地数据管理",
        ];
        label(
            c,
            titles[page],
            rect(SIDEBAR + 32.0, 24.0, width - 32.0, 62.0),
            26.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            subtitles[page],
            rect(SIDEBAR + 33.0, 66.0, width - 32.0, 92.0),
            13.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_ui.width = width;
        self.settings_ui.height = height;
        let viewport = rect(
            SIDEBAR + 1.0,
            CONTENT_TOP,
            width - 1.0,
            (height - 44.0).max(CONTENT_TOP),
        );
        self.settings_ui.viewport = viewport;
        self.settings_ui.slider_rects.clear();
        c.push_clip(viewport);
        let content_height = match page {
            0 => self.draw_wallpaper_settings(c, index, width)?,
            1 => self.draw_partition_settings(c, index, width)?,
            2 => self.draw_calendar_settings(c, index, width)?,
            _ => self.draw_general_settings(c, index, width)?,
        };
        c.pop_clip();
        self.settings_ui.max_scroll[page] = (content_height - viewport.height()).max(0.0);
        let scroll = self.settings_ui.scroll[page].min(self.settings_ui.max_scroll[page]);
        if scroll != self.settings_ui.scroll[page] {
            self.settings_ui.scroll[page] = scroll;
        }
        let mouse = self.panes[index].mouse;
        let bar = rect(width - 11.0, CONTENT_TOP + 4.0, width - 5.0, height - 51.0);
        widgets::draw_scrollbar(
            c,
            &theme,
            bar,
            content_height,
            scroll,
            contains(bar, mouse.0, mouse.1),
            1.0,
        );
        c.fill_rect(
            rect(SIDEBAR + 1.0, height - 44.0, width, height),
            theme.settings_content_bg,
        );
        divider(c, &theme, SIDEBAR + 24.0, height - 44.0, width - 24.0);
        label(
            c,
            &self.status,
            rect(SIDEBAR + 32.0, height - 37.0, width - 25.0, height - 9.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        if page == 0 && self.settings_ui.scale_open && !modal_open {
            self.draw_scale_dropdown(c, index, width);
        }
        if modal_open {
            // Only the modal's hit targets participate while its scrim is shown.
            self.panes[index].hits.clear();
            self.settings_ui.focus_targets.clear();
            if self.settings_ui.batch_rule.is_some() {
                self.draw_batch_modal(c, index, width, height)?;
            } else {
                self.draw_partition_modal(c, index, width, height)?;
            }
        }
        Ok(())
    }

    fn settings_state(&self, index: usize, action: &SettingsAction, disabled: bool) -> WidgetState {
        let wrapped = Action::Settings(action.clone());
        WidgetState {
            hovered: self.panes[index].hovered.as_ref() == Some(&wrapped),
            focused: self.panes[index].focused.as_ref() == Some(&wrapped),
            pressed: matches!(action, SettingsAction::Slider(slider) if self.settings_ui.active_slider == Some(*slider)),
            disabled,
        }
    }

    fn settings_hit(&mut self, index: usize, r: R, action: SettingsAction) {
        self.settings_ui.focus_targets.push((r, action.clone()));
        let is_sidebar = matches!(action, SettingsAction::Page(_));
        let is_modal = self.settings_ui.modal_open();
        let viewport = self.settings_ui.viewport;
        let r = if !is_sidebar && !is_modal {
            rect(
                r.left.max(viewport.left),
                r.top.max(viewport.top),
                r.right.min(viewport.right),
                r.bottom.min(viewport.bottom),
            )
        } else {
            r
        };
        if r.width() > 0.0 && r.height() > 0.0 {
            self.panes[index].hits.push(Hit {
                rect: r,
                action: Action::Settings(action),
            });
        }
    }

    fn settings_button(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        presentation: SettingsButton<'_>,
        action: SettingsAction,
        disabled: bool,
    ) {
        let theme = self.theme();
        widgets::draw_button(
            c,
            &theme,
            r,
            presentation.label,
            presentation.icon,
            presentation.kind,
            self.settings_state(index, &action, disabled),
        );
        if !disabled {
            self.settings_hit(index, r, action);
        }
    }

    fn settings_toggle(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        on: bool,
        action: SettingsAction,
        disabled: bool,
    ) {
        let theme = self.theme();
        widgets::draw_toggle(
            c,
            &theme,
            r,
            on,
            self.settings_state(index, &action, disabled),
        );
        if !disabled {
            self.settings_hit(index, r, action);
        }
    }

    fn settings_slider(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        value: f32,
        slider: SettingsSlider,
    ) {
        let action = SettingsAction::Slider(slider);
        let theme = self.theme();
        widgets::draw_slider(
            c,
            &theme,
            r,
            value.clamp(0.0, 1.0),
            self.settings_state(index, &action, false),
        );
        self.settings_ui.slider_rects.push((slider, r));
        self.settings_hit(
            index,
            rect(r.left - 5.0, r.top - 5.0, r.right + 5.0, r.bottom + 5.0),
            action,
        );
    }

    pub(super) fn settings_action(&mut self, action: SettingsAction) -> Result<()> {
        if self.settings_ui.modal_guard || self.settings_ui.reconciling {
            return Ok(());
        }
        if self.settings_ui.new_partition.is_some()
            && !matches!(
                action,
                SettingsAction::FocusEdit(_)
                    | SettingsAction::NewPartitionKind(_)
                    | SettingsAction::NewPartitionFolder
                    | SettingsAction::CreatePartition
                    | SettingsAction::CancelModal
            )
        {
            return Ok(());
        }
        if self.settings_ui.batch_rule.is_some()
            && !matches!(
                action,
                SettingsAction::FocusEdit(_)
                    | SettingsAction::BatchKind(_)
                    | SettingsAction::BatchMonth(_)
                    | SettingsAction::BatchDate(_)
                    | SettingsAction::BatchWeekday(_)
                    | SettingsAction::BatchMonthday(_)
                    | SettingsAction::SaveBatchRule
                    | SettingsAction::CancelBatchRule
            )
        {
            return Ok(());
        }
        let affects_calendar = matches!(
            action,
            SettingsAction::ToggleLunar
                | SettingsAction::ToggleTerms
                | SettingsAction::ToggleFestivals
                | SettingsAction::ToggleWeekStart
        );
        if let Some(hwnd) = self.window(SETTINGS)
            && let Some(index) = self.pane_index(hwnd)
        {
            self.panes[index].focused = Some(Action::Settings(action.clone()));
        }
        match action {
            SettingsAction::Page(page) => {
                self.save_settings_edits()?;
                self.settings_release()?;
                self.settings_page = page.min(3);
                self.settings_ui.rename = None;
                self.settings_ui.delete_confirm = None;
                self.settings_ui.batch_delete_confirm = None;
                self.settings_ui.restore_path = None;
                self.settings_ui.scale_open = false;
                self.settings_ui.active_slider = None;
                if let Some(hwnd) = self.window(SETTINGS)
                    && let Some(index) = self.pane_index(hwnd)
                {
                    self.panes[index].focused =
                        Some(Action::Settings(SettingsAction::Page(self.settings_page)));
                }
                self.build_settings()?;
                if page == 0 {
                    self.start_thumbnails();
                }
            }
            SettingsAction::FocusEdit(id) => {
                if let Some(edit) = self.controls.get(&id).copied() {
                    unsafe {
                        let _ = SetFocus(Some(edit));
                    }
                }
            }
            SettingsAction::Slider(slider) => {
                self.settings_ui.active_slider = Some(slider);
                if let Some(hwnd) = self.window(SETTINGS)
                    && let Some(index) = self.pane_index(hwnd)
                {
                    let (x, y) = self.panes[index].mouse;
                    self.settings_pointer(x, y, true)?;
                }
            }
            other => {
                if !self.wallpaper_settings_action(&other)?
                    && !self.partition_settings_action(&other)?
                    && !self.calendar_settings_action(&other)?
                {
                    self.general_settings_action(&other)?;
                }
            }
        }
        self.build_settings()?;
        if affects_calendar && let Some(hwnd) = self.window(CAL) {
            self.invalidate_hwnd(hwnd);
        }
        if affects_calendar && let Some(hwnd) = self.window(MEMO) {
            self.invalidate_hwnd(hwnd);
        }
        self.invalidate_settings();
        Ok(())
    }

    pub(super) fn settings_wheel(&mut self, x: f32, y: f32, delta: f32) -> Result<()> {
        if self.settings_ui.modal_open()
            || self.settings_ui.modal_guard
            || self.settings_ui.reconciling
        {
            return Ok(());
        }
        if !contains(self.settings_ui.viewport, x, y) {
            return Ok(());
        }
        if self.settings_page == 0
            && self.settings_ui.wallpaper_video == Some(true)
            && contains(self.settings_ui.video_grid, x, y)
            && let Some(next) = nested_wheel_scroll(
                self.settings_ui.video_scroll,
                self.settings_ui.video_grid_max_scroll,
                delta,
                96.0,
            )
        {
            self.settings_ui.video_scroll = next;
            self.settings_ui.scale_open = false;
            self.invalidate_settings();
            return self.present_settings();
        }
        if self.settings_page == 0
            && self.settings_ui.wallpaper_video != Some(true)
            && contains(self.settings_ui.bing_strip, x, y)
            && let Some(next) = nested_wheel_scroll(
                self.settings_ui.bing_scroll,
                self.bing_strip_max_scroll(),
                delta,
                88.0,
            )
        {
            self.settings_ui.bing_scroll = next;
            self.settings_ui.scale_open = false;
            self.invalidate_settings();
            return self.present_settings();
        }
        let page = self.settings_page.min(3) as usize;
        self.settings_ui.scroll[page] = (self.settings_ui.scroll[page] - delta / 120.0 * 48.0)
            .clamp(0.0, self.settings_ui.max_scroll[page]);
        self.settings_ui.scale_open = false;
        self.build_settings()?;
        self.present_settings()
    }

    fn present_settings(&mut self) -> Result<()> {
        let Some(hwnd) = self.window(SETTINGS) else {
            return Ok(());
        };
        if self.settings_ui.reconciling {
            return Ok(());
        }
        self.settings_ui.reconciling = true;
        let result = (|| -> Result<()> {
            // Present the DComp surface first, then paint GDI children at their new positions.
            self.redraw(hwnd)?;
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            let edits: Vec<_> = self
                .settings_ui
                .edit_layouts
                .values()
                .filter(|layout| layout.visible)
                .map(|layout| layout.hwnd)
                .collect();
            for edit in edits {
                unsafe {
                    if IsWindowVisible(edit).as_bool() {
                        let _ = InvalidateRect(Some(edit), None, true);
                        let _ = UpdateWindow(edit);
                    }
                }
            }
            Ok(())
        })();
        self.settings_ui.reconciling = false;
        result
    }

    fn invalidate_settings(&self) {
        if let Some(hwnd) = self.window(SETTINGS) {
            self.invalidate_hwnd(hwnd);
        }
    }

    pub(super) fn settings_pointer(&mut self, x: f32, _y: f32, dragging: bool) -> Result<()> {
        if !dragging {
            return Ok(());
        }
        let Some(slider) = self.settings_ui.active_slider else {
            return Ok(());
        };
        let Some((_, bounds)) = self
            .settings_ui
            .slider_rects
            .iter()
            .find(|(kind, _)| *kind == slider)
            .copied()
        else {
            return Ok(());
        };
        let ratio = ((x - bounds.left) / bounds.width().max(1.0)).clamp(0.0, 1.0);
        self.apply_settings_slider(slider, ratio)?;
        self.settings_ui.slider_dirty = true;
        self.invalidate_settings();
        Ok(())
    }

    fn apply_settings_slider(&mut self, slider: SettingsSlider, ratio: f32) -> Result<()> {
        match slider {
            SettingsSlider::Dim => {
                self.config.wallpaper.dim = ratio;
                self.refresh_backdrop()?;
                self.invalidate();
            }
            SettingsSlider::Blur => {
                self.config.wallpaper.blur = (ratio * 32.0 * 10.0).round() / 10.0;
                self.invalidate();
            }
            SettingsSlider::Opacity => {
                self.config.panel_opacity = 0.20 + ratio * 0.80;
                self.refresh_theme();
            }
            SettingsSlider::Ratio => {
                self.apply_split_live(0.20 + ratio * 0.65)?;
                self.invalidate();
            }
        }
        Ok(())
    }

    pub(super) fn settings_release(&mut self) -> Result<()> {
        let slider = self.settings_ui.active_slider;
        let split_pending = slider == Some(SettingsSlider::Ratio) || self.split_baseline.is_some();
        if split_pending && (self.settings_ui.slider_dirty || self.split_baseline.is_some()) {
            self.persist_layout()?;
        } else if self.settings_ui.slider_dirty {
            self.config.save(&self.paths)?;
        }
        self.settings_ui.active_slider = None;
        self.settings_ui.slider_dirty = false;
        self.invalidate_settings();
        Ok(())
    }

    pub(super) fn settings_key(&mut self, vk: usize, shift: bool) -> Result<()> {
        if self.settings_ui.modal_guard || self.settings_ui.reconciling {
            return Ok(());
        }
        let Some(hwnd) = self.window(SETTINGS) else {
            return Ok(());
        };
        let Some(index) = self.pane_index(hwnd) else {
            return Ok(());
        };
        if vk == VK_ESCAPE.0 as usize {
            if self.settings_ui.batch_rule.is_some() {
                return self.settings_action(SettingsAction::CancelBatchRule);
            }
            if self.settings_ui.new_partition.is_some() {
                return self.settings_action(SettingsAction::CancelModal);
            }
            if self.settings_ui.scale_open {
                self.settings_ui.scale_open = false;
                self.invalidate_hwnd(hwnd);
                return Ok(());
            }
            if self.settings_ui.rename.is_some() {
                return self.settings_action(SettingsAction::RenameCancel);
            }
            self.settings_ui.delete_confirm = None;
            self.settings_ui.batch_delete_confirm = None;
            self.settings_ui.restore_path = None;
            self.build_settings()?;
            self.invalidate_hwnd(hwnd);
            return Ok(());
        }
        let focus = self.panes[index].focused.clone();
        if vk == VK_TAB.0 as usize {
            let targets = self.settings_ui.focus_targets.clone();
            let actions: Vec<_> = targets
                .iter()
                .map(|(_, action)| Action::Settings(action.clone()))
                .collect();
            if actions.is_empty() {
                return Ok(());
            }
            let current = focus
                .as_ref()
                .and_then(|focused| actions.iter().position(|action| action == focused));
            let next = match (current, shift) {
                (Some(0), true) => actions.len() - 1,
                (Some(current), true) => current - 1,
                (Some(current), false) => (current + 1) % actions.len(),
                (None, true) => actions.len() - 1,
                (None, false) => 0,
            };
            let action = actions[next].clone();
            let bounds = targets[next].0;
            if !matches!(action, Action::Settings(SettingsAction::Page(_)))
                && !self.settings_ui.modal_open()
            {
                let page = self.settings_page.min(3) as usize;
                let viewport = self.settings_ui.viewport;
                if bounds.top < viewport.top + 8.0 {
                    self.settings_ui.scroll[page] = (self.settings_ui.scroll[page]
                        - (viewport.top + 8.0 - bounds.top))
                        .max(0.0);
                }
                if bounds.bottom > viewport.bottom - 8.0 {
                    self.settings_ui.scroll[page] =
                        (self.settings_ui.scroll[page] + bounds.bottom - viewport.bottom + 8.0)
                            .min(self.settings_ui.max_scroll[page]);
                }
                self.build_settings()?;
            }
            self.panes[index].focused = Some(action.clone());
            if let Action::Settings(SettingsAction::FocusEdit(id)) = action {
                if let Some(edit) = self.controls.get(&id) {
                    unsafe {
                        let _ = SetFocus(Some(*edit));
                    }
                }
            } else {
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                }
            }
            self.invalidate_hwnd(hwnd);
            self.present_settings()?;
            return Ok(());
        }
        if let Some(Action::Settings(action)) = focus {
            let arrow = vk == VK_LEFT.0 as usize
                || vk == VK_RIGHT.0 as usize
                || vk == VK_UP.0 as usize
                || vk == VK_DOWN.0 as usize;
            if let SettingsAction::Slider(slider) = action
                && arrow
            {
                let direction = if vk == VK_RIGHT.0 as usize || vk == VK_UP.0 as usize {
                    1.0
                } else {
                    -1.0
                };
                let current = match slider {
                    SettingsSlider::Dim => self.config.wallpaper.dim,
                    SettingsSlider::Blur => self.config.wallpaper.blur / 32.0,
                    SettingsSlider::Opacity => (self.config.panel_opacity - 0.20) / 0.80,
                    SettingsSlider::Ratio => (self.config.left_ratio - 0.20) / 0.65,
                };
                self.apply_settings_slider(
                    slider,
                    (current + direction * if shift { 0.10 } else { 0.01 }).clamp(0.0, 1.0),
                )?;
                if slider == SettingsSlider::Ratio {
                    self.persist_layout()?;
                } else {
                    self.config.save(&self.paths)?;
                }
                self.invalidate_hwnd(hwnd);
                return Ok(());
            }
            if let SettingsAction::Page(page) = action
                && arrow
            {
                let next = if vk == VK_DOWN.0 as usize || vk == VK_RIGHT.0 as usize {
                    (page + 1) % 4
                } else {
                    (page + 3) % 4
                };
                return self.settings_action(SettingsAction::Page(next));
            }
            if arrow {
                let increment = if vk == VK_RIGHT.0 as usize || vk == VK_DOWN.0 as usize {
                    1
                } else {
                    -1
                };
                let next = match &action {
                    SettingsAction::Theme(current) => Some(SettingsAction::Theme(
                        (*current as i32 + increment).rem_euclid(3) as u32,
                    )),
                    SettingsAction::VideoQuality(current) => {
                        let modes = VIDEO_QUALITY_MODES;
                        let position = modes.iter().position(|mode| mode == current).unwrap_or(0);
                        Some(SettingsAction::VideoQuality(
                            modes[(position as i32 + increment).rem_euclid(modes.len() as i32)
                                as usize],
                        ))
                    }
                    SettingsAction::NewPartitionKind(current) => {
                        Some(SettingsAction::NewPartitionKind(
                            (*current as i32 + increment).rem_euclid(2) as u32,
                        ))
                    }
                    SettingsAction::ScheduleMode(current) => Some(SettingsAction::ScheduleMode(
                        (*current as i32 + increment).rem_euclid(4) as u32,
                    )),
                    SettingsAction::BatchKind(current) => Some(SettingsAction::BatchKind(
                        (*current as i32 + increment).rem_euclid(3) as u32,
                    )),
                    SettingsAction::Scale(current) => Some(SettingsAction::Scale(
                        (*current as i32 + increment).rem_euclid(3) as u32,
                    )),
                    _ => None,
                };
                if let Some(next) = next {
                    self.panes[index].focused = Some(Action::Settings(next.clone()));
                    return self.settings_action(next);
                }
            }
            if vk == VK_SPACE.0 as usize || vk == VK_RETURN.0 as usize {
                if matches!(action, SettingsAction::Slider(_)) {
                    return Ok(());
                }
                return self.settings_action(action);
            }
        }
        if !self.settings_ui.modal_open() && (vk == VK_NEXT.0 as usize || vk == VK_PRIOR.0 as usize)
        {
            let direction = if vk == VK_NEXT.0 as usize { 1.0 } else { -1.0 };
            let page = self.settings_page.min(3) as usize;
            self.settings_ui.scroll[page] = (self.settings_ui.scroll[page]
                + direction * self.settings_ui.viewport.height() * 0.8)
                .clamp(0.0, self.settings_ui.max_scroll[page]);
            self.build_settings()?;
            self.present_settings()?;
        }
        Ok(())
    }

    pub(super) fn settings_edit(&mut self, id: u32, notification: u32) -> Result<()> {
        if !is_settings_edit(id) || self.settings_ui.reconciling {
            return Ok(());
        }
        if notification == EN_SETFOCUS {
            if let Some(hwnd) = self.window(SETTINGS)
                && let Some(index) = self.pane_index(hwnd)
            {
                self.panes[index].focused = Some(Action::Settings(SettingsAction::FocusEdit(id)));
            }
            self.invalidate_settings();
        }
        if (BATCH_CONTENT_EDIT..=BATCH_END_EDIT).contains(&id) {
            return self.batch_settings_edit(id, notification);
        }
        if notification == EDIT_CANCEL {
            if id == NEW_NAME_EDIT {
                return self.settings_action(SettingsAction::CancelModal);
            }
            if id == RENAME_EDIT {
                return self.settings_action(SettingsAction::RenameCancel);
            }
            if (LABEL_EDIT..LABEL_EDIT + 8).contains(&id)
                && let Some(edit) = self.controls.get(&id)
            {
                set_text(*edit, &self.config.color_labels[(id - LABEL_EDIT) as usize]);
            }
            self.focus_settings_window();
            return Ok(());
        }
        if id == NEW_NAME_EDIT {
            if let Some(edit) = self.controls.get(&id)
                && let Some(modal) = self.settings_ui.new_partition.as_mut()
            {
                modal.name = text(*edit);
                modal.error.clear();
            }
            if notification == EDIT_COMMIT {
                return self.settings_action(SettingsAction::CreatePartition);
            }
            if notification == EN_CHANGE {
                self.invalidate_settings();
            }
            return Ok(());
        }
        if notification == EDIT_COMMIT || notification == EN_KILLFOCUS {
            if id == RENAME_EDIT {
                if notification == EDIT_COMMIT {
                    self.commit_partition_rename()?;
                } else if let Some(edit) = self.controls.get(&id) {
                    self.settings_ui.rename_text = text(*edit);
                }
            } else if (LABEL_EDIT..LABEL_EDIT + 8).contains(&id) {
                self.commit_color_label(id)?;
            }
            if notification == EDIT_COMMIT {
                self.focus_settings_window();
            }
        }
        Ok(())
    }

    fn focus_settings_window(&self) {
        if let Some(hwnd) = self.window(SETTINGS) {
            unsafe {
                let _ = SetFocus(Some(hwnd));
            }
        }
    }

    fn save_settings_edits(&mut self) -> Result<()> {
        let ids: Vec<_> = self
            .controls
            .keys()
            .copied()
            .filter(|id| (LABEL_EDIT..LABEL_EDIT + 8).contains(id))
            .collect();
        for id in ids {
            self.commit_color_label(id)?;
        }
        if self.settings_ui.rename.is_some() {
            self.commit_partition_rename()?;
        }
        Ok(())
    }

    fn settings_content_height(&self) -> Result<f32> {
        Ok(match self.settings_page.min(3) {
            0 => self.wallpaper_settings_content_height(),
            1 => {
                64.0 + self.store.partitions()?.len() as f32 * 90.0
                    + if self.settings_ui.delete_confirm.is_some() {
                        64.0
                    } else {
                        0.0
                    }
                    + 8.0
                    + 516.0
            }
            2 => self.calendar_settings_content_height()?,
            _ => {
                if self.settings_ui.restore_path.is_some() {
                    610.0
                } else {
                    520.0
                }
            }
        })
    }

    fn settings_origin(&self) -> (f32, f32, f32) {
        (
            SIDEBAR + 32.0,
            CONTENT_TOP - self.settings_ui.scroll[self.settings_page.min(3) as usize],
            self.settings_ui.width - 32.0,
        )
    }
}

fn nested_wheel_scroll(current: f32, maximum: f32, delta: f32, step: f32) -> Option<f32> {
    let next = (current - delta / 120.0 * step).clamp(0.0, maximum.max(0.0));
    ((next - current).abs() > 0.5).then_some(next)
}

fn is_settings_edit(id: u32) -> bool {
    (LABEL_EDIT..LABEL_EDIT + 8).contains(&id)
        || id == RENAME_EDIT
        || id == NEW_NAME_EDIT
        || (BATCH_CONTENT_EDIT..=BATCH_END_EDIT).contains(&id)
}

fn modal_rect(width: f32, height: f32) -> R {
    let width_modal = 480.0_f32.min((width - 48.0).max(280.0));
    let left = (width - width_modal) / 2.0;
    let top = ((height - 410.0) / 2.0).max(20.0);
    rect(left, top, left + width_modal, top + 410.0)
}

#[cfg(test)]
mod tests {
    use super::nested_wheel_scroll;

    #[test]
    fn nested_wheel_yields_at_both_boundaries_and_for_empty_content() {
        for step in [88.0, 96.0] {
            assert_eq!(nested_wheel_scroll(0.0, 300.0, 120.0, step), None);
            assert_eq!(nested_wheel_scroll(300.0, 300.0, -120.0, step), None);
            for delta in [-120.0, 0.0, 120.0] {
                assert_eq!(nested_wheel_scroll(0.0, 0.0, delta, step), None);
            }
        }
    }

    #[test]
    fn nested_wheel_consumes_only_a_visible_change() {
        for step in [88.0, 96.0] {
            assert_eq!(nested_wheel_scroll(0.0, 300.0, -120.0, step), Some(step));
            assert_eq!(
                nested_wheel_scroll(300.0, 300.0, 120.0, step),
                Some(300.0 - step)
            );
            assert_eq!(nested_wheel_scroll(299.0, 300.0, -120.0, step), Some(300.0));
            assert_eq!(nested_wheel_scroll(1.0, 300.0, 120.0, step), Some(0.0));
            assert_eq!(nested_wheel_scroll(299.5, 300.0, -120.0, step), None);
            assert_eq!(nested_wheel_scroll(0.5, 300.0, 120.0, step), None);
            assert_eq!(nested_wheel_scroll(150.0, 300.0, 0.0, step), None);
        }
    }
}
