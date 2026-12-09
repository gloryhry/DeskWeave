use crate::native::*;
use crate::{
    layout,
    theme::{PALETTE, Theme, alpha, hex},
    widgets::{self, ButtonKind, WidgetState},
};
use anyhow::{Context, Result, anyhow};
use chrono::{Datelike, Local, NaiveDate};
use deskweave_core::*;
use deskweave_render::{
    Canvas, Color, FontWeight, Glyph, PreparedImage, Rect as R, TextAlign, TextStyle, VAlign,
    prepare_background,
};
use deskweave_win_host as host;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::*,
        UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::*,
};
mod backdrop;
mod calendar;
mod countdown;
mod memo;
mod partition;
mod settings;

const CLASS: PCWSTR = w!("DeskWeave.Native.Window");
const TRAY: u32 = WM_APP + 10;
const WORK: u32 = WM_APP + 11;
const SHELL_CHANGED: u32 = WM_APP + 14;
const EXPORT_DRAG: u32 = WM_APP + 15;
const CLOSE_MEMO: u32 = WM_APP + 16;
const VIDEO_FRAME: u32 = WM_APP + 17;
const CLOCK_TIMER: usize = 1;
const REFRESH_TIMER: usize = 3;
const HOST_TIMER: usize = 4;
const UI_TIMER: usize = 5;
const DESKTOP_CLEANUP_TIMER: usize = 6;
const VIDEO_OCCLUSION_TIMER: usize = 7;
const VIDEO_DIAGNOSTIC_TIMER: usize = 8;
const BG: isize = 1;
const CAL: isize = 2;
const DIV: isize = 3;
const SETTINGS: isize = 4;
const MEMO: isize = 5;
const COUNTDOWN: isize = 6;
const COUNTDOWN_EDITOR: isize = 7;
const PART: isize = 1000;
thread_local! { static APP:Cell<*mut App>=const{Cell::new(std::ptr::null_mut())}; }

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Previous,
    Next,
    Today,
    Month,
    Year,
    Date(NaiveDate),
    File(i64, usize),
    PartitionMenu(i64),
    PartitionCollapse(i64),
    JumpMonth(u32),
    Memo(memo::MemoAction),
    Countdown(countdown::CountdownAction),
    Settings(settings::SettingsAction),
}
struct Hit {
    rect: R,
    action: Action,
}
struct Pane {
    hwnd: HWND,
    kind: isize,
    canvas: Option<Canvas>,
    hits: Vec<Hit>,
    drop_target: Option<host::FileDropRegistration>,
    render_failed: bool,
    render_recovery_attempted: bool,
    hovered: Option<Action>,
    focused: Option<Action>,
    mouse: (f32, f32),
}
enum WorkResult {
    DirectoryRefresh(
        Vec<host::ShellItem>,
        HashMap<i64, Vec<host::ShellItem>>,
        HashMap<i64, Vec<String>>,
        HashMap<String, host::ShellItem>,
    ),
    RefreshFailed(String),
    Wallpaper(u64, PathBuf, Vec<BingImage>),
    Prepared(u64, WallpaperSource, PathBuf, PreparedImage),
    Synced(String),
    SyncDone,
    Thumbnails(Vec<BingImage>, Vec<(String, PreparedImage)>),
    Failed(String),
    DecodeFailed(u64, WallpaperSource, String),
    HistoryWallpaper(u64, NaiveDate, PathBuf),
    VideoProgress(u64, u64, Option<u64>),
    VideoTaskFinished(u64, std::result::Result<backdrop::VideoTaskOutput, String>),
    VideoProxyReady {
        generation: u64,
        source: PathBuf,
        proxy: PathBuf,
    },
    VideoThumbnail {
        epoch: u64,
        id: String,
        image: Option<PreparedImage>,
        prefetched: bool,
        error: Option<String>,
    },
}
#[derive(Clone)]
struct SplitBaseline {
    workspace: R,
    partitions: Vec<(i64, layout::PartitionBox)>,
}
#[derive(Clone, Debug, Default)]
struct DemoOptions {
    desktop_dir: Option<PathBuf>,
    scene: Option<String>,
    date: Option<NaiveDate>,
    duration_ms: Option<u32>,
    path_aliases: Vec<(String, String)>,
}

impl DemoOptions {
    fn parse(args: &[String]) -> Option<Self> {
        let mut options = Self::default();
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "--demo-desktop" if index + 1 < args.len() => {
                    options.desktop_dir = Some(PathBuf::from(&args[index + 1]));
                    index += 2;
                }
                "--demo-scene" if index + 1 < args.len() => {
                    options.scene = Some(args[index + 1].clone());
                    index += 2;
                }
                "--demo-date" if index + 1 < args.len() => {
                    options.date = NaiveDate::parse_from_str(&args[index + 1], "%Y-%m-%d").ok();
                    index += 2;
                }
                "--demo-duration-ms" if index + 1 < args.len() => {
                    options.duration_ms = args[index + 1].parse().ok();
                    index += 2;
                }
                "--demo-path-alias" if index + 1 < args.len() => {
                    if let Some((real, display)) = args[index + 1].split_once('=')
                        && !real.is_empty()
                    {
                        options
                            .path_aliases
                            .push((real.to_owned(), display.to_owned()));
                    }
                    index += 2;
                }
                _ => index += 1,
            }
        }
        let active = options.desktop_dir.is_some()
            || options.scene.is_some()
            || options.date.is_some()
            || options.duration_ms.is_some()
            || !options.path_aliases.is_empty();
        active.then_some(options)
    }

    fn display_path(&self, raw: &str) -> String {
        let normalize = |value: &str| value.replace('/', "\\").trim_end_matches('\\').to_owned();
        let normalized_raw = raw.replace('/', "\\");
        let lower_raw = normalized_raw.to_ascii_lowercase();
        for (real, display) in &self.path_aliases {
            let prefix = normalize(real);
            if prefix.is_empty() {
                continue;
            }
            let lower_prefix = prefix.to_ascii_lowercase();
            if lower_raw == lower_prefix {
                return normalize(display);
            }
            if lower_raw.starts_with(&lower_prefix)
                && normalized_raw
                    .as_bytes()
                    .get(prefix.len())
                    .is_some_and(|byte| *byte == b'\\')
            {
                return format!("{}{}", normalize(display), &normalized_raw[prefix.len()..]);
            }
        }
        raw.to_owned()
    }
}

struct App {
    paths: AppPaths,
    config: AppConfig,
    store: Store,
    panes: Vec<Pane>,
    controller: HWND,
    desktop: Vec<host::ShellItem>,
    files: HashMap<i64, Vec<host::ShellItem>>,
    partitions_cache: Vec<Partition>,
    icons: HashMap<String, host::OwnedIcon>,
    host: Option<host::DesktopHost>,
    takeover: Option<host::DesktopTakeover>,
    attachments: Vec<host::Attachment>,
    tray: Option<host::TrayIcon>,
    monitor: host::MonitorInfo,
    dpi: f32,
    year: i32,
    month: u32,
    year_view: bool,
    year_scroll: f32,
    selected: HashSet<String>,
    partition_drag: Option<partition::PartitionDrag>,
    split_dragging: bool,
    split_baseline: Option<SplitBaseline>,
    decode_running: bool,
    decode_again: bool,
    preview_background: bool,
    partition_ui: HashMap<i64, partition::PartitionUiState>,
    settings_ui: settings::SettingsUi,
    memo_ui: memo::MemoUi,
    countdown_ui: countdown::CountdownUi,
    system_dark: bool,
    edit_brush: HBRUSH,
    memo_edit_brush: HBRUSH,
    settings_bg_brush: HBRUSH,
    memo_date: Option<NaiveDate>,
    memo_pinned: bool,
    memo_dirty: bool,
    ime: bool,
    pending_date: Option<Option<NaiveDate>>,
    controls: HashMap<u32, HWND>,
    memo_todos: Vec<Todo>,
    settings_page: u32,
    bing: Vec<BingImage>,
    wallpaper: Option<PathBuf>,
    video: backdrop::VideoState,
    sender: mpsc::Sender<WorkResult>,
    receiver: mpsc::Receiver<WorkResult>,
    status: String,
    preview: bool,
    demo: Option<DemoOptions>,
    no_autostart: bool,
    offline: bool,
    desktop_frames: u64,
    syncing: bool,
    started: Instant,
    quit: bool,
    wallpaper_generation: u64,
    wallpaper_request: u64,
    folder_cache: HashMap<i64, Vec<host::ShellItem>>,
    resolved_refs: HashMap<String, host::ShellItem>,
    refresh_inflight: bool,
    refresh_again: bool,
    shell_registrations: Vec<u32>,
    watched_paths: Vec<PathBuf>,
    pending_export: Option<(HWND, Vec<host::ShellItem>)>,
    exporting_items: Vec<host::ShellItem>,
    host_retries: u32,
    last_day: NaiveDate,
}

fn hr<T>(r: host::HostResult<T>) -> Result<T> {
    r.map_err(|s| anyhow!(s))
}
fn windows_dpi(hwnd: HWND) -> f32 {
    unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96. }
}
fn rect(l: f32, t: f32, r: f32, b: f32) -> R {
    R {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}
fn contains(r: R, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
fn compare_shell_items(a: &host::ShellItem, b: &host::ShellItem) -> std::cmp::Ordering {
    a.category
        .cmp(&b.category)
        .then_with(|| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        })
        .then_with(|| a.parsing_name.cmp(&b.parsing_name))
}

fn reference_shell_item(reference: &deskweave_core::ShellItem) -> host::ShellItem {
    let file_path = if reference.parsing_name.starts_with("::") {
        None
    } else {
        Some(PathBuf::from(&reference.parsing_name))
    };
    host::ShellItem {
        category: host::classify_shell_item(&reference.parsing_name, file_path.as_deref()),
        display_name: reference
            .display_name
            .clone()
            .unwrap_or_else(|| reference.parsing_name.clone()),
        parsing_name: reference.parsing_name.clone(),
        file_path,
    }
}

fn read_folder_items(path: &std::path::Path) -> Vec<host::ShellItem> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut items: Vec<_> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let path = entry.path();
            let parsing_name = path.to_string_lossy().into_owned();
            host::ShellItem {
                category: host::classify_shell_item(&parsing_name, Some(&path)),
                parsing_name,
                display_name: entry.file_name().to_string_lossy().into_owned(),
                file_path: Some(path),
            }
        })
        .collect();
    items.sort_by(compare_shell_items);
    items
}

fn log(paths: &AppPaths, message: &str) {
    use std::io::Write;
    let file = paths.root.join("deskweave.log");
    if std::fs::metadata(&file)
        .map(|m| m.len() > 1_000_000)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(&file, paths.root.join("deskweave.previous.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(f, "{} {message}", Local::now().to_rfc3339());
    }
}

pub fn run() -> Result<()> {
    let process_started = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let profile = args
        .iter()
        .position(|a| a == "--profile")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let preview = args.iter().any(|s| s == "--preview" || s == "--smoke-test");
    let demo = preview.then(|| DemoOptions::parse(&args)).flatten();
    let host_smoke = args.iter().any(|s| s == "--host-smoke-test");
    let no_autostart = preview || host_smoke || args.iter().any(|s| s == "--no-autostart");
    let paths = if let Some(p) = &profile {
        AppPaths::at(p)
    } else {
        AppPaths::discover()?
    };
    let legacy_root = if profile.is_none() {
        AppPaths::legacy_default_root()
    } else {
        None
    };
    let _ole = hr(host::OleApartment::initialize())?;
    let mutex_name = if preview {
        "Local\\DeskWeave.preview"
    } else {
        "Local\\DeskWeave.desktop"
    };
    let Some(_single) = hr(host::SingleInstance::acquire(mutex_name))? else {
        if !args.iter().any(|s| s == "--autostart") {
            unsafe {
                let title = if preview {
                    w!("DeskWeave preview controller")
                } else {
                    w!("DeskWeave controller")
                };
                let existing = FindWindowW(CLASS, title);
                if let Ok(hwnd) = existing {
                    let _ = PostMessageW(Some(hwnd), WM_APP + 12, WPARAM(0), LPARAM(0));
                }
            }
        }
        return Ok(());
    };
    let _legacy_single = if !preview {
        Some(
            hr(host::SingleInstance::acquire("Local\\bizhi.desktop"))?.ok_or_else(|| {
                anyhow!("检测到旧版 bizhi 正在运行，请先从托盘退出旧版程序后再启动 DeskWeave")
            })?,
        )
    } else {
        None
    };
    if !preview
        && let Some(old_root) = legacy_root.as_deref()
        && old_root.join("desktop-recovery.json").exists()
    {
        hr(host::recover_pending_desktop(
            &old_root.join("desktop-recovery.json"),
        ))
        .context("恢复旧版桌面接管状态失败")?;
    }
    migrate_legacy_dir(legacy_root.as_deref(), &paths.root)?;
    paths.ensure()?;
    if !preview {
        hr(host::recover_pending_desktop(
            &paths.root.join("desktop-recovery.json"),
        ))
        .context("恢复上次桌面接管状态失败")?;
    }
    let config = AppConfig::load(&paths)?;
    let store = Store::open(&paths.database)?;
    if let Some(old_root) = legacy_root.as_deref() {
        store.rewrite_state_path_prefix("bing_current_path", old_root, &paths.root)?;
    }
    store.migrate_palette_v2()?;
    let newly_created = store.partitions()?.is_empty();
    if newly_created {
        store.add_partition("桌面", PartitionKind::Virtual, None)?;
    }
    let monitor = hr(host::primary_monitor())?;
    if args.iter().any(|s| s == "--diagnose") {
        let report = format!(
            "DeskWeave {}\n主屏: {:?}\n桌面宿主: {}\n分区数: {}\n预期自启: {}\n注册自启: {}\n",
            env!("CARGO_PKG_VERSION"),
            monitor,
            host::DesktopHost::discover().is_ok(),
            store.partitions()?.len(),
            config.auto_start,
            host::autostart_enabled()
        );
        std::fs::write(paths.root.join("diagnostics.txt"), &report)?;
        return Ok(());
    }
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let icon = app_icon();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: icon,
            hIconSm: icon,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let (sender, receiver) = mpsc::channel();
        let today = Local::now().date_naive();
        let mut app = Box::new(App {
            paths,
            config,
            store,
            panes: vec![],
            controller: HWND::default(),
            desktop: vec![],
            files: HashMap::new(),
            partitions_cache: vec![],
            icons: HashMap::new(),
            host: None,
            takeover: None,
            attachments: vec![],
            tray: None,
            dpi: monitor.dpi as f32 / 96.,
            monitor,
            year: today.year(),
            month: today.month(),
            year_view: false,
            year_scroll: 0.,
            selected: HashSet::new(),
            partition_drag: None,
            split_dragging: false,
            split_baseline: None,
            decode_running: false,
            decode_again: false,
            preview_background: false,
            partition_ui: HashMap::new(),
            settings_ui: settings::SettingsUi::default(),
            memo_ui: memo::MemoUi::default(),
            countdown_ui: countdown::CountdownUi::default(),
            system_dark: host::system_uses_dark_theme(),
            edit_brush: HBRUSH::default(),
            memo_edit_brush: HBRUSH::default(),
            settings_bg_brush: HBRUSH::default(),
            memo_date: None,
            memo_pinned: false,
            memo_dirty: false,
            ime: false,
            pending_date: None,
            controls: HashMap::new(),
            memo_todos: vec![],
            settings_page: 0,
            bing: vec![],
            wallpaper: None,
            video: backdrop::VideoState::default(),
            sender,
            receiver,
            status: "正在初始化桌面…".into(),
            preview,
            demo,
            no_autostart,
            offline: host_smoke || args.iter().any(|s| s == "--offline"),
            desktop_frames: 0,
            syncing: false,
            started: process_started,
            quit: false,
            wallpaper_generation: 0,
            wallpaper_request: 0,
            folder_cache: HashMap::new(),
            resolved_refs: HashMap::new(),
            refresh_inflight: false,
            refresh_again: false,
            shell_registrations: vec![],
            watched_paths: vec![],
            pending_export: None,
            exporting_items: vec![],
            host_retries: 0,
            last_day: today,
        });
        APP.with(|p| p.set(&mut *app));
        app.initialize_default_layout(newly_created)?;
        app.refresh_theme();
        app.controller = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            if preview {
                w!("DeskWeave preview controller")
            } else {
                w!("DeskWeave controller")
            },
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            Some(std::ptr::null()),
        )?;
        app.video.session_registered = host::register_session_notification(app.controller);
        app.video.runtime_available = find_existing_ffmpeg_runtime(&app.paths).is_some()
            || backdrop::embedded_ffmpeg_pack().is_some();
        app.refresh_video_cache();
        let icon = app_icon();
        match hr(host::TrayIcon::new(
            app.controller,
            1,
            TRAY,
            icon,
            "DeskWeave · 桌面分区与日历壁纸",
        )) {
            Ok(tray) => app.tray = Some(tray),
            Err(error) if preview || host_smoke => {
                log(&app.paths, &format!("预览/冒烟模式跳过托盘注册：{error:#}"));
            }
            Err(error) => return Err(error),
        }
        app.desktop = if let Some(dir) = app.demo.as_ref().and_then(|d| d.desktop_dir.as_deref()) {
            read_folder_items(dir)
        } else {
            hr(host::enumerate_desktop_items())?
        };
        app.countdown_ui.events = app.store.countdown_events()?;
        app.refresh_files()?;
        app.wallpaper = match app.config.wallpaper.source {
            WallpaperSource::System => None,
            WallpaperSource::Local => app.config.wallpaper.local_image.clone(),
            WallpaperSource::Bing => app.store.get_state("bing_current_path")?.map(PathBuf::from),
            WallpaperSource::Video => app.config.wallpaper.video_path.clone(),
        }
        .filter(|p| p.exists());
        if let Ok(bytes) = std::fs::read(
            app.paths
                .wallpapers
                .join("bing")
                .join(format!("history-{}.json", app.config.wallpaper.market)),
        ) {
            app.bing = serde_json::from_slice(&bytes).unwrap_or_default();
        }
        if let Err(e) = app.rebuild_panes() {
            app.status = format!("桌面嵌入不可用：{e:#}");
            log(&app.paths, &app.status);
            app.schedule_host_retry();
            app.open_settings()?;
        } else {
            app.status = if preview {
                "预览模式：未隐藏图标，未修改自启".into()
            } else {
                "桌面已就绪".into()
            };
        }
        if !no_autostart && app.takeover.as_ref().is_some_and(|t| t.is_active()) {
            hr(host::set_autostart(app.config.auto_start))?;
            app.config.save(&app.paths)?;
        }
        app.schedule_midnight();
        app.setup_file_watches()?;
        app.queue_refresh();
        app.apply_demo_scene()?;
        if args.iter().any(|s| s == "--smoke-test") || host_smoke {
            SetTimer(Some(app.controller), 99, 8_000, None);
            app.open_settings()?;
        }
        if !args.iter().any(|s| s == "--autostart") && !preview {
            app.open_settings()?;
        }
        if !preview && !host_smoke && !args.iter().any(|s| s == "--offline") {
            app.start_sync(false);
        }
        log(
            &app.paths,
            &format!(
                "initialized_ms={} preview={preview}",
                app.started.elapsed().as_millis()
            ),
        );
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Native child controls consume their own key messages. Handle Esc
            // before dispatch so it also works from checkboxes and color buttons.
            if msg.message == WM_KEYDOWN
                && msg.wParam.0 == VK_ESCAPE.0 as usize
                && !app.ime
                && app.window(MEMO) == Some(GetAncestor(msg.hwnd, GA_ROOT))
            {
                if let Err(error) = app.memo_escape() {
                    app.fault(error);
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        app.shutdown();
        APP.with(|p| p.set(std::ptr::null_mut()));
    }
    Ok(())
}

impl App {
    pub(super) fn display_demo_path(&self, raw: &str) -> String {
        self.demo
            .as_ref()
            .map_or_else(|| raw.to_owned(), |demo| demo.display_path(raw))
    }

    fn apply_demo_scene(&mut self) -> Result<()> {
        let Some(demo) = self.demo.clone() else {
            return Ok(());
        };
        if let Some(ms) = demo.duration_ms {
            unsafe {
                SetTimer(Some(self.controller), 99, ms.max(500), None);
            }
        }
        let Some(scene) = demo.scene.as_deref() else {
            return Ok(());
        };
        match scene {
            "desktop" => {
                self.year_view = false;
                self.countdown_ui.expanded = false;
                self.update_calendar_layout()?;
            }
            "memo" => {
                let date = demo.date.unwrap_or_else(|| Local::now().date_naive());
                self.year_view = false;
                self.year = date.year();
                self.month = date.month();
                self.countdown_ui.expanded = true;
                self.update_calendar_layout()?;
                self.memo_pinned = true;
                self.open_memo(Some(date))?;
            }
            "year" => {
                self.year_view = true;
                self.update_calendar_layout()?;
            }
            "dark" => {
                self.year_view = false;
                self.countdown_ui.expanded = true;
                self.update_calendar_layout()?;
            }
            "settings-partitions" => {
                self.settings_page = 1;
                self.open_settings()?;
            }
            "settings-calendar" => {
                self.settings_page = 2;
                self.open_settings()?;
            }
            _ => {}
        }
        self.apply_demo_z_order(scene);
        Ok(())
    }

    fn apply_demo_z_order(&self, scene: &str) {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            if scene.starts_with("settings-") {
                if let Some(hwnd) = self.window(SETTINGS) {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                    let _ = SetForegroundWindow(hwnd);
                }
                return;
            }
            if let Some(hwnd) = self.window(BG) {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
            for pane in self.panes.iter().filter(|pane| pane.kind >= PART) {
                let _ = SetWindowPos(pane.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
            for kind in [DIV, CAL] {
                if let Some(hwnd) = self.window(kind) {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                }
            }
            if !self.year_view
                && let Some(hwnd) = self.window(COUNTDOWN)
            {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
            if let Some(hwnd) = self.window(MEMO) {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
        }
    }

    pub(super) fn theme(&self) -> Theme {
        Theme::resolve(
            self.config.theme_mode,
            self.system_dark,
            self.config.panel_opacity,
        )
    }
    pub(super) fn refresh_theme(&mut self) {
        let theme = self.theme();
        unsafe {
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            if !self.memo_edit_brush.is_invalid() {
                let _ = DeleteObject(self.memo_edit_brush.into());
            }
            if !self.settings_bg_brush.is_invalid() {
                let _ = DeleteObject(self.settings_bg_brush.into());
            }
            self.edit_brush = CreateSolidBrush(COLORREF(theme.edit_bg_rgb));
            self.memo_edit_brush = CreateSolidBrush(COLORREF(theme.memo_edit_bg_rgb));
            let bg = theme.settings_content_bg;
            let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
            self.settings_bg_brush = CreateSolidBrush(COLORREF(
                channel(bg[0]) | (channel(bg[1]) << 8) | (channel(bg[2]) << 16),
            ));
            for &edit in self.controls.values() {
                let _ = InvalidateRect(Some(edit), None, true);
            }
        }
        if let Some(hwnd) = self.window(SETTINGS) {
            set_window_dark_titlebar(hwnd, theme.is_dark);
        }
        if let Some(hwnd) = self.window(COUNTDOWN_EDITOR) {
            set_window_dark_titlebar(hwnd, theme.is_dark);
        }
        if self.config.wallpaper.source == WallpaperSource::Video && self.video.first_frame {
            self.video.backdrop_dirty = true;
        }
        self.invalidate();
    }
    pub(super) fn ensure_ui_timer(&self) {
        unsafe {
            SetTimer(Some(self.controller), UI_TIMER, 16, None);
        }
    }
    pub(super) fn zones(&self) -> layout::DesktopZones {
        layout::DesktopZones::compute(
            self.monitor.work_rect.width() as f32 / self.dpi,
            self.monitor.work_rect.height() as f32 / self.dpi,
            self.config.left_ratio,
        )
    }
    pub(super) fn workspace(&self) -> R {
        self.zones().workspace
    }
    fn visual_screen_rect(&self, r: R, padded: bool) -> host::Rect {
        let pad = if padded { layout::CARD_SHADOW_PAD } else { 0. };
        let wr = self.monitor.work_rect;
        host::Rect {
            left: wr.left + ((r.left - pad) * self.dpi).round() as i32,
            top: wr.top + ((r.top - pad) * self.dpi).round() as i32,
            right: wr.left + ((r.right + pad) * self.dpi).round() as i32,
            bottom: wr.top + ((r.bottom + pad) * self.dpi).round() as i32,
        }
    }
    pub(super) fn partition_screen_rect(&self, p: &Partition) -> host::Rect {
        let area = self.workspace();
        self.visual_screen_rect(
            rect(
                area.left + p.x,
                area.top + p.y,
                area.left + p.x + p.width,
                area.top
                    + p.y
                    + if p.collapsed {
                        layout::COLLAPSED_H
                    } else {
                        p.height
                    },
            ),
            true,
        )
    }
    pub(super) fn screen_origin(&self, hwnd: HWND) -> (f32, f32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut r);
        }
        (
            (r.left - self.monitor.monitor_rect.left) as f32 / self.dpi,
            (r.top - self.monitor.monitor_rect.top) as f32 / self.dpi,
        )
    }
    pub(super) fn draw_frosted(&self, canvas: &mut Canvas, hwnd: HWND, w: f32, h: f32) {
        let theme = self.theme();
        let pad = layout::CARD_SHADOW_PAD;
        canvas.frosted_card(
            rect(pad, pad, w - pad, h - pad),
            self.screen_origin(hwnd),
            12.,
            theme.card_tint,
            theme.card_border,
            host::system_desktop_background_color(),
            theme.card_shadow_alpha,
        );
    }
    /// Native EDIT hosts retain GDI redirection and need an opaque client area.
    pub(super) fn draw_frosted_full(&self, canvas: &mut Canvas, hwnd: HWND, w: f32, h: f32) {
        let theme = self.theme();
        canvas.frosted_card(
            rect(0.0, 0.0, w, h),
            self.screen_origin(hwnd),
            0.0,
            theme.card_tint,
            theme.card_border,
            host::system_desktop_background_color(),
            0.0,
        );
    }
    pub(super) fn reposition_pane(&mut self, hwnd: HWND, r: host::Rect) -> Result<()> {
        if let Some(host) = &mut self.host {
            if host.attachments().iter().any(|a| a.window == hwnd) {
                hr(host.reposition_interactive(hwnd, r))?;
            } else {
                unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.width().max(1),
                        r.height().max(1),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )?;
                }
            }
        } else {
            unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.width().max(1),
                    r.height().max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
            }
        }
        for attachment in &mut self.attachments {
            if attachment.window == hwnd {
                attachment.screen_rect = r;
            }
        }
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        Ok(())
    }
    pub(super) fn update_calendar_layout(&mut self) -> Result<()> {
        let zones = self.zones();
        if let Some(hwnd) = self.window(CAL) {
            self.reposition_pane(
                hwnd,
                self.visual_screen_rect(
                    if self.year_view {
                        zones.calendar_year
                    } else {
                        zones.calendar_month
                    },
                    true,
                ),
            )?;
        }
        self.reposition_memo()?;
        if let Some(hwnd) = self.window(COUNTDOWN) {
            let bounds = if self.countdown_ui.expanded {
                zones.countdown_expanded
            } else {
                zones.countdown_collapsed
            };
            self.reposition_pane(hwnd, self.visual_screen_rect(bounds, true))?;
            unsafe {
                let _ = ShowWindow(
                    hwnd,
                    if self.year_view {
                        SW_HIDE
                    } else {
                        SW_SHOWNOACTIVATE
                    },
                );
            }
        }
        Ok(())
    }
    fn initialize_default_layout(&mut self, newly_created: bool) -> Result<()> {
        if newly_created || self.store.get_state("layout_v2_initialized")?.as_deref() != Some("1") {
            let mut parts = self.store.partitions()?;
            let raw_default = parts.len() == 1
                && (parts[0].x == 0. || parts[0].x == 24.)
                && (parts[0].y == 0. || parts[0].y == 24.)
                && parts[0].width == 260.
                && parts[0].height == 200.;
            if newly_created || raw_default {
                let count = parts.iter().filter(|p| !p.hidden).count();
                let defaults = layout::compute_default_partitions(count, self.workspace());
                for (p, r) in parts.iter_mut().filter(|p| !p.hidden).zip(defaults) {
                    p.x = r.left;
                    p.y = r.top;
                    p.width = r.width();
                    p.height = r.height();
                    self.store.save_partition(p)?;
                }
            }
            self.store.set_state("layout_v2_initialized", "1")?;
        }
        Ok(())
    }
    pub(super) fn reset_default_layout(&mut self) -> Result<()> {
        self.config.left_ratio = 0.68;
        let mut parts: Vec<_> = self
            .store
            .partitions()?
            .into_iter()
            .filter(|p| !p.hidden)
            .collect();
        let rects = layout::compute_default_partitions(parts.len(), self.workspace());
        for (part, r) in parts.iter_mut().zip(rects) {
            part.x = r.left;
            part.y = r.top;
            part.width = r.width();
            part.height = r.height();
            part.collapsed = false;
            self.store.save_partition(part)?;
        }
        self.config.save(&self.paths)?;
        self.split_baseline = None;
        self.sync_partition_panes()?;
        self.sync_chrome_layout()
    }

    pub(super) fn sync_chrome_layout(&mut self) -> Result<()> {
        if let Some(hwnd) = self.window(DIV) {
            self.reposition_pane(hwnd, self.visual_screen_rect(self.zones().splitter, false))?;
        }
        self.update_calendar_layout()
    }

    fn begin_split_preview(&mut self) {
        self.split_baseline = Some(SplitBaseline {
            workspace: self.workspace(),
            partitions: self
                .partitions_cache
                .iter()
                .filter(|partition| !partition.hidden)
                .map(|partition| {
                    (
                        partition.id,
                        layout::PartitionBox {
                            rect: partition::local_partition_rect(partition),
                            collapsed: partition.collapsed,
                        },
                    )
                })
                .collect(),
        });
    }

    pub(super) fn apply_split_live(&mut self, ratio: f32) -> Result<()> {
        // Also capture the first settings-slider update; every subsequent frame
        // uses this immutable geometry instead of repeatedly squeezing live HWNDs.
        if self.split_baseline.is_none() {
            self.begin_split_preview();
        }
        let baseline = self
            .split_baseline
            .clone()
            .expect("split baseline captured");
        let boxes: Vec<_> = baseline
            .partitions
            .iter()
            .map(|(_, partition)| *partition)
            .collect();
        self.config.left_ratio = ratio.clamp(0.20, 0.85);
        let zones = self.zones();
        if let Some(hwnd) = self.window(DIV) {
            self.reposition_pane(hwnd, self.visual_screen_rect(zones.splitter, false))?;
        }
        self.update_calendar_layout()?;
        let scaled =
            layout::scale_partitions_to_workspace(&boxes, baseline.workspace, zones.workspace);
        for ((id, _), bounds) in baseline.partitions.into_iter().zip(scaled) {
            if let Some(hwnd) = self.window(PART + id as isize) {
                self.reposition_pane(
                    hwnd,
                    self.visual_screen_rect(
                        rect(
                            zones.workspace.left + bounds.left,
                            zones.workspace.top + bounds.top,
                            zones.workspace.left + bounds.right,
                            zones.workspace.top + bounds.bottom,
                        ),
                        true,
                    ),
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn persist_layout(&mut self) -> Result<()> {
        let area = self.workspace();
        let wr = self.monitor.work_rect;
        for mut p in self.store.partitions()? {
            if let Some(hwnd) = self.window(PART + p.id as isize) {
                let mut r = RECT::default();
                unsafe {
                    GetWindowRect(hwnd, &mut r)?;
                }
                p.x = (r.left - wr.left) as f32 / self.dpi + layout::CARD_SHADOW_PAD - area.left;
                p.y = (r.top - wr.top) as f32 / self.dpi + layout::CARD_SHADOW_PAD - area.top;
                p.width =
                    ((r.right - r.left) as f32 / self.dpi - layout::CARD_SHADOW_PAD * 2.).max(1.);
                if !p.collapsed {
                    p.height = ((r.bottom - r.top) as f32 / self.dpi
                        - layout::CARD_SHADOW_PAD * 2.)
                        .max(1.);
                }
                self.store.save_partition(&p)?;
            }
        }
        self.refresh_partitions_cache()?;
        self.config.save(&self.paths)?;
        self.split_baseline = None;
        Ok(())
    }
    pub(super) fn toggle_partition(&mut self, id: i64) -> Result<()> {
        if let Some(mut part) = self.store.partitions()?.into_iter().find(|p| p.id == id) {
            part.collapsed = !part.collapsed;
            self.store.save_partition(&part)?;
            if !part.collapsed {
                let mut visible: Vec<_> = self
                    .store
                    .partitions()?
                    .into_iter()
                    .filter(|partition| !partition.hidden)
                    .collect();
                let active = visible.iter().position(|partition| partition.id == id);
                let boxes: Vec<_> = visible
                    .iter()
                    .map(|partition| layout::PartitionBox {
                        rect: partition::local_partition_rect(partition),
                        collapsed: partition.collapsed,
                    })
                    .collect();
                let resolved = layout::resolve_non_overlapping_layout(
                    &boxes,
                    active,
                    None,
                    None,
                    self.workspace(),
                );
                for (partition, bounds) in visible.iter_mut().zip(resolved) {
                    if partition::local_partition_rect(partition) != bounds {
                        partition::apply_rect(partition, bounds);
                        self.store.save_partition(partition)?;
                    }
                }
            }
            self.sync_partition_panes()?;
        }
        Ok(())
    }
    pub(super) fn refresh_partitions_cache(&mut self) -> Result<()> {
        self.partitions_cache = self.store.partitions()?;
        Ok(())
    }
    pub(super) fn sync_partition_panes(&mut self) -> Result<()> {
        self.refresh_partitions_cache()?;
        let mut parts = self.partitions_cache.clone();
        let workspace = self.workspace();
        let boxes: Vec<_> = parts
            .iter()
            .filter(|partition| !partition.hidden)
            .map(|partition| layout::PartitionBox {
                rect: layout::clamp_partition_to_workspace(
                    partition::local_partition_rect(partition),
                    workspace,
                    partition.collapsed,
                ),
                collapsed: partition.collapsed,
            })
            .collect();
        let clamped: Vec<_> = boxes.iter().map(|item| item.rect).collect();
        let bounds = if layout::has_overlap(&clamped) {
            layout::resolve_non_overlapping_layout(&boxes, None, None, None, workspace)
        } else {
            clamped
        };
        for (partition, bounds) in parts
            .iter_mut()
            .filter(|partition| !partition.hidden)
            .zip(bounds)
        {
            if partition::local_partition_rect(partition) != bounds {
                partition::apply_rect(partition, bounds);
                self.store.save_partition(partition)?;
            }
        }
        let ids: HashSet<_> = parts
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| PART + p.id as isize)
            .collect();
        let removed: Vec<_> = self
            .panes
            .iter()
            .filter(|p| p.kind >= PART && !ids.contains(&p.kind))
            .map(|p| p.hwnd)
            .collect();
        for hwnd in removed {
            if let Some(host) = &mut self.host {
                host.detach_interactive(hwnd);
            }
            self.attachments.retain(|a| a.window != hwnd);
            if let Some(i) = self.pane_index(hwnd) {
                self.panes.remove(i);
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        for part in parts.into_iter().filter(|p| !p.hidden) {
            let pr = self.partition_screen_rect(&part);
            let kind = PART + part.id as isize;
            if let Some(hwnd) = self.window(kind) {
                self.reposition_pane(hwnd, pr)?;
                continue;
            }
            let pid = part.id;
            let hwnd = self.new_pane(kind, &format!("DeskWeave {}", part.title), pr, false)?;
            if let Some(host) = &mut self.host {
                self.attachments
                    .push(hr(host.attach_interactive(hwnd, pr))?);
            }
            let registration = hr(host::register_file_drop(
                hwnd,
                part.kind == PartitionKind::Virtual,
                move |drop| {
                    let ptr = APP.with(|cell| cell.get());
                    if ptr.is_null() {
                        return false;
                    }
                    let app = unsafe { &mut *ptr };
                    match app.accept_file_drop(pid, drop) {
                        Ok(()) => true,
                        Err(error) => {
                            app.fault(error);
                            false
                        }
                    }
                },
            ))?;
            if let Some(i) = self.pane_index(hwnd) {
                self.panes[i].drop_target = Some(registration);
            }
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.refresh_partitions_cache()?;
        self.setup_file_watches()?;
        self.invalidate();
        Ok(())
    }
    fn pane_index(&self, hwnd: HWND) -> Option<usize> {
        self.panes.iter().position(|p| p.hwnd == hwnd)
    }
    fn window(&self, kind: isize) -> Option<HWND> {
        self.panes.iter().find(|p| p.kind == kind).map(|p| p.hwnd)
    }
    pub(super) fn invalidate_hwnd(&self, hwnd: HWND) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    fn invalidate(&self) {
        for p in &self.panes {
            self.invalidate_hwnd(p.hwnd);
        }
    }
    fn fault(&mut self, e: anyhow::Error) {
        let message = format!("{e:#}");
        if self.status != message {
            log(&self.paths, &message);
        }
        self.status = message;
        unsafe {
            if let Some(hwnd) = self.window(SETTINGS) {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            if let Some(hwnd) = self.window(MEMO) {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }
    fn shutdown(&mut self) {
        if self.quit {
            return;
        }
        self.quit = true;
        self.stop_video_playback();
        self.cancel_video_task();
        if self.video.session_registered {
            host::unregister_session_notification(self.controller);
            self.video.session_registered = false;
        }
        let _ = self.flush_memo();
        self.close_countdown_editor();
        self.takeover = None;
        self.tray = None;
        self.attachments.clear();
        self.clear_file_watches();
        log(
            &self.paths,
            &format!(
                "shutdown uptime_ms={} desktop_frames={}",
                self.started.elapsed().as_millis(),
                self.desktop_frames
            ),
        );
        unsafe {
            let panes = std::mem::take(&mut self.panes);
            for p in panes {
                let hwnd = p.hwnd;
                drop(p);
                let _ = DestroyWindow(hwnd);
            }
            let _ = DestroyWindow(self.controller);
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            if !self.memo_edit_brush.is_invalid() {
                let _ = DeleteObject(self.memo_edit_brush.into());
            }
            if !self.settings_bg_brush.is_invalid() {
                let _ = DeleteObject(self.settings_bg_brush.into());
            }
        }
    }
    fn new_pane(&mut self, kind: isize, title: &str, r: host::Rect, normal: bool) -> Result<HWND> {
        unsafe {
            let style = if kind == MEMO || kind == COUNTDOWN_EDITOR {
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS
            } else if normal {
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_CLIPSIBLINGS
            } else {
                WS_POPUP
            };
            let ex = if kind == MEMO || kind == COUNTDOWN_EDITOR {
                WS_EX_TOOLWINDOW
            } else if normal {
                WS_EX_APPWINDOW
            } else if self.preview && kind == CAL {
                WS_EX_APPWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP
            } else {
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP
            };
            let create = || {
                CreateWindowExW(
                    ex,
                    CLASS,
                    &HSTRING::from(title),
                    style,
                    r.left,
                    r.top,
                    r.width(),
                    r.height(),
                    None,
                    None,
                    None,
                    Some(kind as *const _),
                )
            };
            let hwnd = if !normal {
                if let Some(desktop) = &self.host {
                    desktop.with_dpi_context(create)?
                } else {
                    create()?
                }
            } else {
                create()?
            };
            let canvas = match if kind == BG {
                Canvas::new_opaque(hwnd)
            } else {
                Canvas::new(hwnd)
            } {
                Ok(mut c) => {
                    c.set_dpi(if normal {
                        windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32
                    } else {
                        self.dpi * 96.
                    });
                    Some(c)
                }
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e.into());
                }
            };
            if kind == SETTINGS {
                self.reset_video_thumbnails();
            }
            self.panes.push(Pane {
                hwnd,
                kind,
                canvas,
                hits: vec![],
                drop_target: None,
                render_failed: false,
                render_recovery_attempted: false,
                hovered: None,
                focused: None,
                mouse: (-1., -1.),
            });
            Ok(hwnd)
        }
    }
    fn rebuild_panes(&mut self) -> Result<()> {
        let result = self.rebuild_panes_inner();
        if result.is_err()
            && let Some(lease) = self.takeover.as_mut()
            && let Err(error) = lease.restore()
        {
            log(&self.paths, &format!("桌面恢复待重试：{error}"));
        }
        result
    }
    fn rebuild_panes_inner(&mut self) -> Result<()> {
        self.stop_video_playback();
        self.cancel_video_task();
        self.cancel_partition_drag();
        if self.split_dragging || self.split_baseline.is_some() {
            let _ = self.persist_layout();
        }
        self.split_dragging = false;
        self.split_baseline = None;
        unsafe {
            let _ = ReleaseCapture();
        }
        self.attachments.clear();
        self.preview_background = false;
        let old: Vec<_> = self
            .panes
            .iter()
            .filter(|p| p.kind != SETTINGS && p.kind != MEMO && p.kind != COUNTDOWN_EDITOR)
            .map(|p| p.hwnd)
            .collect();
        for hwnd in old {
            if let Some(i) = self.pane_index(hwnd) {
                self.panes.remove(i);
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        self.monitor = hr(host::primary_monitor())?;
        self.dpi = self.monitor.dpi as f32 / 96.;
        let mr = self.monitor.monitor_rect;
        if !self.preview {
            self.host = Some(hr(host::DesktopHost::discover())?);
        }
        // The system wallpaper is already supplied by Explorer. Avoid allocating a
        // full-screen composition swap chain until an app wallpaper is selected.
        if self.preview || self.config.wallpaper.source != WallpaperSource::System {
            let bg = self.new_pane(BG, "DeskWeave 壁纸", mr, false)?;
            if let Some(h) = &mut self.host {
                self.attachments.push(hr(h.attach_background(bg, mr))?);
            }
            unsafe {
                if self.preview {
                    let _ = SetWindowPos(
                        bg,
                        Some(HWND_BOTTOM),
                        mr.left,
                        mr.top,
                        mr.width(),
                        mr.height(),
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                } else {
                    let _ = ShowWindow(bg, SW_SHOWNOACTIVATE);
                }
            }
        }
        let zones = self.zones();
        let calendar = if self.year_view {
            zones.calendar_year
        } else {
            zones.calendar_month
        };
        let cr = self.visual_screen_rect(calendar, true);
        let cal = self.new_pane(CAL, "DeskWeave 日历", cr, false)?;
        if let Some(h) = &mut self.host {
            self.attachments.push(hr(h.attach_interactive(cal, cr))?);
        }
        unsafe {
            let _ = ShowWindow(cal, SW_SHOWNOACTIVATE);
        }
        let countdown_bounds = if self.countdown_ui.expanded {
            zones.countdown_expanded
        } else {
            zones.countdown_collapsed
        };
        let countdown_rect = self.visual_screen_rect(countdown_bounds, true);
        let countdown = self.new_pane(COUNTDOWN, "DeskWeave 倒计时", countdown_rect, false)?;
        if let Some(h) = &mut self.host {
            self.attachments
                .push(hr(h.attach_interactive(countdown, countdown_rect))?);
        }
        unsafe {
            // DesktopHost validates every interactive attachment before takeover.
            // Apply the year-view hide only after that validation has completed.
            let _ = ShowWindow(countdown, SW_SHOWNOACTIVATE);
        }
        let dr = self.visual_screen_rect(zones.splitter, false);
        let div = self.new_pane(DIV, "DeskWeave 分界", dr, false)?;
        if let Some(h) = &mut self.host {
            self.attachments.push(hr(h.attach_interactive(div, dr))?);
        }
        unsafe {
            let _ = ShowWindow(div, SW_SHOWNOACTIVATE);
        }
        self.sync_partition_panes()?;
        self.refresh_backdrop()?;
        // Submit every interactive surface before taking ownership of desktop
        // icons. Any drawing failure leaves the original Shell icons available.
        let desktop_windows: Vec<_> = self
            .panes
            .iter()
            .filter(|p| p.kind != SETTINGS && p.kind != MEMO && p.kind != COUNTDOWN_EDITOR)
            .map(|p| p.hwnd)
            .collect();
        for hwnd in desktop_windows {
            self.redraw(hwnd).context("桌面首帧绘制失败")?;
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
        }
        if !self.preview {
            let desktop = self.host.as_mut().unwrap();
            if let Some(takeover) = self.takeover.as_mut().filter(|lease| lease.is_active()) {
                hr(desktop.resume_takeover(takeover))?;
            } else {
                self.takeover = Some(hr(
                    desktop.take_over_icons(&self.paths.root.join("desktop-recovery.json"))
                )?);
            }
            unsafe {
                SetTimer(Some(self.controller), DESKTOP_CLEANUP_TIMER, 250, None);
            }
        }
        self.setup_file_watches()?;
        self.update_calendar_layout()?;
        self.host_retries = 0;
        self.queue_refresh();
        self.invalidate();
        Ok(())
    }
    fn refresh_files(&mut self) -> Result<()> {
        self.refresh_partitions_cache()?;
        let parts = self.partitions_cache.clone();
        let references = parts
            .iter()
            .map(|p| Ok((p.id, self.store.items(p.id)?)))
            .collect::<Result<HashMap<_, _>>>()?;
        let assigned: HashSet<_> = parts
            .iter()
            .filter(|p| p.id != 1 && p.kind == PartitionKind::Virtual)
            .flat_map(|p| references.get(&p.id).into_iter().flatten())
            .map(|item| item.parsing_name.clone())
            .collect();
        let mut files = HashMap::new();
        for p in parts {
            let refs = references.get(&p.id).cloned().unwrap_or_default();
            let mut items = if p.kind == PartitionKind::Folder {
                self.folder_cache.get(&p.id).cloned().unwrap_or_default()
            } else {
                let mut items = if p.id == 1 {
                    self.desktop
                        .iter()
                        .filter(|item| !assigned.contains(&item.parsing_name))
                        .cloned()
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                for reference in &refs {
                    if (p.id == 1 && assigned.contains(&reference.parsing_name))
                        || items
                            .iter()
                            .any(|item| item.parsing_name == reference.parsing_name)
                    {
                        continue;
                    }
                    let resolved = self
                        .desktop
                        .iter()
                        .find(|item| item.parsing_name == reference.parsing_name)
                        .or_else(|| self.resolved_refs.get(&reference.parsing_name))
                        .cloned()
                        .unwrap_or_else(|| reference_shell_item(reference));
                    // Background reconciliation removes references; never show a local
                    // missing file as a placeholder while that refresh is in flight.
                    if host::shell_item_exists(
                        &resolved.parsing_name,
                        resolved.file_path.as_deref(),
                    ) {
                        items.push(resolved);
                    }
                }
                items
            };
            if p.kind == PartitionKind::Virtual && self.store.is_partition_custom_sorted(p.id)? {
                let order: HashMap<_, _> = refs
                    .iter()
                    .map(|item| (item.parsing_name.as_str(), item.sort_order))
                    .collect();
                items.sort_by(|a, b| {
                    order
                        .get(a.parsing_name.as_str())
                        .copied()
                        .unwrap_or(i32::MAX)
                        .cmp(
                            &order
                                .get(b.parsing_name.as_str())
                                .copied()
                                .unwrap_or(i32::MAX),
                        )
                        .then_with(|| compare_shell_items(a, b))
                });
            } else {
                items.sort_by(compare_shell_items);
            }
            files.insert(p.id, items);
        }
        self.files = files;
        self.invalidate();
        Ok(())
    }
    fn classify_items(&mut self, items: Vec<host::ShellItem>, target: i64) -> Result<()> {
        let partitions = self.store.partitions()?;
        for item in items {
            for partition in &partitions {
                if partition.kind == PartitionKind::Virtual {
                    for old in self.store.items(partition.id)? {
                        if old.parsing_name == item.parsing_name {
                            self.store.delete_item(old.id)?;
                        }
                    }
                }
            }
            if target != 1
                || !self
                    .desktop
                    .iter()
                    .any(|existing| existing.parsing_name == item.parsing_name)
            {
                self.store
                    .add_item(target, &item.parsing_name, Some(&item.display_name))?;
            }
        }
        self.refresh_files()?;
        self.setup_file_watches()?;
        self.queue_refresh();
        Ok(())
    }
    fn accept_file_drop(&mut self, pid: i64, drop: host::FileDrop) -> Result<()> {
        let partition = self
            .store
            .partitions()?
            .into_iter()
            .find(|p| p.id == pid)
            .context("目标分区已删除")?;
        if partition.kind == PartitionKind::Folder {
            if drop.operation == host::DropOperation::Link {
                return Err(anyhow!("映射目录支持复制或移动；请将快捷入口拖入分类分区"));
            }
            let destination = PathBuf::from(partition.target_path.context("映射目录没有路径")?);
            hr(host::shell_transfer_files(
                self.controller,
                &drop.paths,
                &destination,
                drop.operation == host::DropOperation::Move,
            ))?;
            self.queue_refresh();
        } else {
            let items = drop
                .paths
                .iter()
                .map(|path| hr(host::shell_item_from_path(path)))
                .collect::<Result<Vec<_>>>()?;
            self.classify_items(items, pid)?;
        }
        Ok(())
    }
    fn clear_file_watches(&mut self) {
        for id in self.shell_registrations.drain(..) {
            unsafe {
                let _ = windows::Win32::UI::Shell::SHChangeNotifyDeregister(id);
            }
        }
        self.watched_paths.clear();
    }
    fn setup_file_watches(&mut self) -> Result<()> {
        use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
        let mut paths = vec![];
        if let Some(dir) = self.demo.as_ref().and_then(|d| d.desktop_dir.as_ref()) {
            paths.push(dir.clone());
        } else {
            for folder in [FOLDERID_Desktop, FOLDERID_PublicDesktop] {
                unsafe {
                    if let Ok(path) = SHGetKnownFolderPath(&folder, KNOWN_FOLDER_FLAG(0), None) {
                        let value = path.to_string().ok();
                        CoTaskMemFree(Some(path.0.cast()));
                        if let Some(value) = value {
                            paths.push(PathBuf::from(value));
                        }
                    }
                }
            }
        }
        let partitions = self.store.partitions()?;
        for partition in &partitions {
            if partition.kind == PartitionKind::Folder
                && let Some(path) = &partition.target_path
            {
                paths.push(PathBuf::from(path));
            }
        }
        let recursive_paths: HashSet<_> = paths.iter().cloned().collect();
        let mut external_parents = Vec::new();
        for partition in partitions
            .iter()
            .filter(|p| p.kind == PartitionKind::Virtual)
        {
            for reference in self.store.items(partition.id)? {
                if reference.parsing_name.starts_with("::")
                    || reference.parsing_name.starts_with(r"\\")
                {
                    continue;
                }
                if let Some(parent) = std::path::Path::new(&reference.parsing_name).parent()
                    && parent.is_dir()
                {
                    external_parents.push(parent.to_owned());
                }
            }
        }
        external_parents.sort();
        external_parents.dedup();
        paths.extend(external_parents.into_iter().take(64));
        paths.sort();
        paths.dedup();
        if paths == self.watched_paths && !self.shell_registrations.is_empty() {
            return Ok(());
        }
        self.clear_file_watches();
        let events = (SHCNE_CREATE.0
            | SHCNE_DELETE.0
            | SHCNE_MKDIR.0
            | SHCNE_RMDIR.0
            | SHCNE_RENAMEITEM.0
            | SHCNE_RENAMEFOLDER.0
            | SHCNE_UPDATEDIR.0
            | SHCNE_UPDATEITEM.0
            | SHCNE_ATTRIBUTES.0) as i32;
        for path in &paths {
            unsafe {
                let name = wide(&path.to_string_lossy());
                let pidl = ILCreateFromPathW(PCWSTR(name.as_ptr()));
                if pidl.is_null() {
                    continue;
                }
                let entry = SHChangeNotifyEntry {
                    pidl,
                    fRecursive: BOOL::from(recursive_paths.contains(path)),
                };
                let registration = SHChangeNotifyRegister(
                    self.controller,
                    SHCNRF_InterruptLevel | SHCNRF_ShellLevel | SHCNRF_NewDelivery,
                    events,
                    SHELL_CHANGED,
                    1,
                    &entry,
                );
                ILFree(Some(pidl));
                if registration != 0 {
                    self.shell_registrations.push(registration);
                }
            }
        }
        // Namespace-level changes cover system icons and icon association updates.
        unsafe {
            if self.demo.is_none()
                && let Ok(pidl) = SHGetSpecialFolderLocation(None, CSIDL_DESKTOP as i32)
            {
                let entry = SHChangeNotifyEntry {
                    pidl,
                    fRecursive: BOOL(0),
                };
                let registration = SHChangeNotifyRegister(
                    self.controller,
                    SHCNRF_ShellLevel | SHCNRF_NewDelivery,
                    (SHCNE_ASSOCCHANGED.0 | SHCNE_UPDATEIMAGE.0 | SHCNE_UPDATEDIR.0) as i32,
                    SHELL_CHANGED,
                    1,
                    &entry,
                );
                ILFree(Some(pidl));
                if registration != 0 {
                    self.shell_registrations.push(registration);
                }
            }
        }
        self.watched_paths = paths;
        if self.shell_registrations.is_empty() && self.demo.is_none() {
            return Err(anyhow!("无法注册桌面文件变更通知，可从托盘手动刷新"));
        }
        Ok(())
    }
    pub(super) fn populate_folder_cache_for(&mut self, partition: &Partition) {
        if partition.kind == PartitionKind::Folder {
            let items = partition
                .target_path
                .as_deref()
                .map(std::path::Path::new)
                .map(read_folder_items)
                .unwrap_or_default();
            self.folder_cache.insert(partition.id, items);
        }
    }

    pub(super) fn queue_refresh(&mut self) {
        if self.refresh_inflight {
            self.refresh_again = true;
            return;
        }
        self.refresh_inflight = true;
        let parts = match self.store.partitions() {
            Ok(parts) => parts,
            Err(e) => {
                self.refresh_inflight = false;
                self.fault(e);
                return;
            }
        };
        let virtual_references = match parts
            .iter()
            .filter(|p| p.kind == PartitionKind::Virtual)
            .map(|p| Ok((p.id, self.store.items(p.id)?)))
            .collect::<Result<Vec<_>>>()
        {
            Ok(items) => items,
            Err(error) => {
                self.refresh_inflight = false;
                self.fault(error);
                return;
            }
        };
        let tx = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        let demo_desktop = self.demo.as_ref().and_then(|d| d.desktop_dir.clone());
        std::thread::spawn(move || {
            let result = (|| -> Result<WorkResult> {
                let _ole = hr(host::OleApartment::initialize())?;
                let desktop = if let Some(dir) = demo_desktop.as_deref() {
                    read_folder_items(dir)
                } else {
                    hr(host::enumerate_desktop_items())?
                };
                let mut folders = HashMap::new();
                for p in parts {
                    if p.kind == PartitionKind::Folder {
                        let items = p
                            .target_path
                            .as_deref()
                            .map(std::path::Path::new)
                            .map(read_folder_items)
                            .unwrap_or_default();
                        folders.insert(p.id, items);
                    }
                }
                let desktop_names: HashSet<_> = desktop
                    .iter()
                    .map(|item| item.parsing_name.as_str())
                    .collect();
                let mut stale_refs = HashMap::<i64, Vec<String>>::new();
                let mut resolved_refs = HashMap::new();
                for (pid, references) in virtual_references {
                    for reference in references {
                        if desktop_names.contains(reference.parsing_name.as_str()) {
                            continue;
                        }
                        let fallback = reference_shell_item(&reference);
                        if !host::shell_item_exists(
                            &fallback.parsing_name,
                            fallback.file_path.as_deref(),
                        ) {
                            stale_refs
                                .entry(pid)
                                .or_default()
                                .push(reference.parsing_name);
                            continue;
                        }
                        // Do not ask Shell to connect to offline network paths.
                        let item = if reference.parsing_name.starts_with(r"\\") {
                            fallback
                        } else {
                            host::shell_item_from_parsing_name(&reference.parsing_name)
                                .unwrap_or(fallback)
                        };
                        resolved_refs.insert(reference.parsing_name, item);
                    }
                }
                Ok(WorkResult::DirectoryRefresh(
                    desktop,
                    folders,
                    stale_refs,
                    resolved_refs,
                ))
            })();
            let _ = tx.send(match result {
                Ok(result) => result,
                Err(e) => WorkResult::RefreshFailed(format!("文件刷新失败：{e:#}")),
            });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }
    fn schedule_midnight(&self) {
        let now = Local::now();
        let tomorrow = now
            .date_naive()
            .succ_opt()
            .and_then(|date| date.and_hms_opt(0, 0, 1));
        let milliseconds = tomorrow
            .map(|time| {
                (time - now.naive_local())
                    .num_milliseconds()
                    .clamp(1000, u32::MAX as i64) as u32
            })
            .unwrap_or(86_400_000);
        unsafe {
            let _ = KillTimer(Some(self.controller), CLOCK_TIMER);
            SetTimer(Some(self.controller), CLOCK_TIMER, milliseconds, None);
        }
    }
    fn schedule_host_retry(&mut self) {
        if self.preview || self.host_retries >= 5 {
            return;
        }
        self.host_retries += 1;
        unsafe {
            SetTimer(
                Some(self.controller),
                HOST_TIMER,
                250 * self.host_retries * self.host_retries,
                None,
            );
        }
    }
    fn redraw(&mut self, hwnd: HWND) -> Result<()> {
        let Some(i) = self.pane_index(hwnd) else {
            return Ok(());
        };
        let kind = self.panes[i].kind;
        if self.panes[i].render_failed {
            return Ok(());
        }
        let Some(mut c) = self.panes[i].canvas.take() else {
            return Ok(());
        };
        let r = client(hwnd);
        let scale = if kind == SETTINGS {
            windows_dpi(hwnd)
        } else {
            self.dpi
        };
        let w = (r.right - r.left) as f32 / scale;
        let h = (r.bottom - r.top) as f32 / scale;
        self.panes[i].hits.clear();
        let live_sync = if kind == BG
            && self.config.wallpaper.source == WallpaperSource::Video
            && self.video.first_frame
            && self.video.backdrop_dirty
        {
            self.sync_live_video_backdrop_on_bg(&mut c)
        } else {
            Ok(())
        };
        let result = match live_sync {
            Ok(()) => {
                c.begin();
                let wallpaper_covers_canvas = kind == BG
                    && self.config.wallpaper.scale_mode == ScaleMode::Fill
                    && ((self.config.wallpaper.source != WallpaperSource::System
                        && self.wallpaper.is_some())
                        || (self.preview && self.preview_background));
                if !wallpaper_covers_canvas {
                    c.clear(if kind == BG {
                        [0., 0., 0., 1.]
                    } else {
                        [0., 0., 0., 0.]
                    });
                }
                let drawn = (|| -> Result<()> {
                    if kind == BG {
                        if (self.config.wallpaper.source != WallpaperSource::System
                            && self.wallpaper.is_some())
                            || (self.preview && self.preview_background)
                        {
                            let mode =
                                format!("{:?}", self.config.wallpaper.scale_mode).to_lowercase();
                            c.background(
                                rect(0., 0., w, h),
                                &mode,
                                self.config.wallpaper.dim,
                                self.config.wallpaper.blur,
                            );
                        } else if self.preview {
                            c.clear([0.055, 0.09, 0.15, 1.]);
                            for n in 0..8 {
                                let y = h * 0.50 + n as f32 * 25.;
                                c.round_rect(
                                    rect(-100. + n as f32 * 60., y, w + 100., h + 200.),
                                    120.,
                                    [
                                        0.05 + n as f32 * 0.009,
                                        0.13 + n as f32 * 0.009,
                                        0.20 + n as f32 * 0.01,
                                        0.45,
                                    ],
                                );
                            }
                        }
                    } else if kind == CAL {
                        self.draw_calendar(&mut c, i, w, h)?;
                    } else if kind == DIV {
                        let theme = self.theme();
                        c.round_rect(
                            rect(w / 2. - 2., h / 2. - 28., w / 2. + 2., h / 2. + 28.),
                            2.,
                            if self.split_dragging || self.panes[i].mouse.0 >= 0. {
                                theme.splitter_pill_active
                            } else {
                                theme.splitter_pill
                            },
                        );
                    } else if kind >= PART {
                        self.draw_partition(&mut c, i, kind as i64 - PART as i64, w, h)?;
                    } else if kind == SETTINGS {
                        self.draw_settings(&mut c, i, w, h)?;
                    } else if kind == COUNTDOWN {
                        self.draw_countdown(&mut c, i, w, h)?;
                    } else if kind == COUNTDOWN_EDITOR {
                        self.draw_countdown_editor(&mut c, i, w, h)?;
                    } else if kind == MEMO {
                        self.draw_memo(&mut c, i, w, h)?;
                    }
                    Ok(())
                })();
                let ended = c.end().map_err(anyhow::Error::from);
                if kind == BG && drawn.is_ok() && ended.is_ok() {
                    self.video_background_submitted();
                }
                drawn.and(ended)
            }
            Err(error) => Err(error),
        };
        if result.is_err() {
            if !self.panes[i].render_recovery_attempted {
                self.panes[i].render_recovery_attempted = true;
                self.stop_video_playback();
                self.cancel_video_task();
                self.reset_video_thumbnails();
                if c.recover().is_ok() {
                    // All panes must rejoin the recovered shared device. Replacing their
                    // surfaces preserves the native EDIT HWNDs and their current drafts.
                    self.panes[i].canvas = Some(c);
                    for other in 0..self.panes.len() {
                        if other == i {
                            continue;
                        }
                        self.panes[other].canvas = None;
                        let handle = self.panes[other].hwnd;
                        let mut recovered = if self.panes[other].kind == BG {
                            Canvas::new_opaque(handle)?
                        } else {
                            Canvas::new(handle)?
                        };
                        recovered.set_dpi(if self.panes[other].kind == SETTINGS {
                            windows_dpi(handle) * 96.
                        } else {
                            self.dpi * 96.
                        });
                        self.panes[other].canvas = Some(recovered);
                        self.panes[other].render_failed = false;
                    }
                    self.refresh_backdrop()?;
                    if self.window(SETTINGS).is_some() {
                        self.start_thumbnails();
                    }
                    self.invalidate();
                    return Ok(());
                }
            }
            self.panes[i].render_failed = true;
            return result;
        }
        self.panes[i].canvas = Some(c);
        self.desktop_frames = self.desktop_frames.saturating_add(1);
        Ok(())
    }
    fn click(&mut self, hwnd: HWND, x: f32, y: f32, _double: bool) -> Result<()> {
        let Some(i) = self.pane_index(hwnd) else {
            return Ok(());
        };
        let action = self.panes[i]
            .hits
            .iter()
            .rev()
            .find(|h| contains(h.rect, x, y))
            .map(|h| h.action.clone());
        if let Some(action) = action {
            match action {
                Action::Settings(action) => self.settings_action(action)?,
                Action::Memo(action) => self.memo_action(action)?,
                Action::Countdown(action) => self.countdown_action(action)?,
                Action::PartitionCollapse(pid) => self.toggle_partition(pid)?,
                Action::PartitionMenu(pid) => self.partition_menu(pid)?,
                other => {
                    self.calendar_action(other)?;
                }
            }
        }
        self.invalidate();
        Ok(())
    }
    fn partition_menu(&mut self, pid: i64) -> Result<()> {
        unsafe {
            let mut pos = POINT::default();
            GetCursorPos(&mut pos)?;
            let mut menu = vec![
                (6001, "打开分区管理"),
                (6002, "折叠 / 展开"),
                (6004, "重命名分区"),
            ];
            if self.store.is_partition_custom_sorted(pid)?
                && self
                    .partitions_cache
                    .iter()
                    .any(|p| p.id == pid && p.kind == PartitionKind::Virtual)
            {
                menu.push((6006, "恢复默认分类排序"));
            }
            if pid != 1 {
                menu.extend([(6005, "隐藏分区"), (6003, "删除分区（保留文件）")]);
            }
            if let Some(id) = hr(host::show_menu(self.controller, pos.x, pos.y, &menu))? {
                match id {
                    6001 => {
                        self.settings_page = 1;
                        self.open_settings()?;
                    }
                    6004 => {
                        self.settings_page = 1;
                        self.open_settings()?;
                        self.settings_action(settings::SettingsAction::Rename(pid))?;
                    }
                    6002 => self.toggle_partition(pid)?,
                    6006 => {
                        self.store.set_partition_custom_sorted(pid, false)?;
                        self.refresh_files()?;
                    }
                    6005 => {
                        if let Some(mut p) =
                            self.store.partitions()?.into_iter().find(|p| p.id == pid)
                        {
                            p.hidden = true;
                            self.store.save_partition(&p)?;
                            self.sync_partition_panes()?;
                        }
                    }
                    6003 => {
                        self.settings_page = 1;
                        self.open_settings()?;
                        self.settings_action(settings::SettingsAction::DeleteConfirm(pid))?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
    fn context_menu(&mut self, hwnd: HWND, mut x: i32, mut y: i32) -> Result<()> {
        let Some(index) = self.pane_index(hwnd) else {
            return Ok(());
        };
        let kind = self.panes[index].kind;
        if kind == CAL {
            let mut point = POINT { x, y };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let date = self.panes[index].hits.iter().find_map(|hit| {
                if contains(
                    hit.rect,
                    point.x as f32 / self.dpi,
                    point.y as f32 / self.dpi,
                ) && let Action::Date(date) = hit.action
                {
                    Some(date)
                } else {
                    None
                }
            });
            if let Some(date) = date {
                let choice = hr(host::show_menu(
                    hwnd,
                    x,
                    y,
                    &[
                        (7001, "设为休息日（休）"),
                        (7002, "设为工作日（班）"),
                        (7003, "恢复默认排班"),
                    ],
                ))?;
                let override_value = match choice {
                    Some(7001) => Some(Some(true)),
                    Some(7002) => Some(Some(false)),
                    Some(7003) => Some(None),
                    _ => None,
                };
                if let Some(value) = override_value {
                    self.store.set_schedule_override(date, value)?;
                    self.invalidate();
                }
            }
            return Ok(());
        }
        if kind < PART {
            return Ok(());
        }
        let keyboard = x == -1 && y == -1;
        if keyboard {
            let mut area = RECT::default();
            unsafe {
                GetWindowRect(hwnd, &mut area)?;
            }
            x = area.left + (24. * self.dpi) as i32;
            y = area.top + (56. * self.dpi) as i32;
        }
        let mut point = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(hwnd, &mut point);
        }
        let clicked = self.panes[index]
            .hits
            .iter()
            .find(|hit| {
                contains(
                    hit.rect,
                    point.x as f32 / self.dpi,
                    point.y as f32 / self.dpi,
                )
            })
            .and_then(|hit| match hit.action {
                Action::File(pid, k) => {
                    self.files.get(&pid).and_then(|files| files.get(k)).cloned()
                }
                _ => None,
            });
        let show_shell = if keyboard {
            !self.selected.is_empty()
        } else if let Some(item) = clicked {
            if !self.selected.contains(&item.parsing_name) {
                self.selected.clear();
                self.selected.insert(item.parsing_name);
            }
            true
        } else {
            self.selected.clear();
            false
        };
        if show_shell {
            let mut seen = HashSet::new();
            let items: Vec<_> = self
                .files
                .values()
                .flatten()
                .filter(|item| {
                    self.selected.contains(&item.parsing_name)
                        && seen.insert(item.parsing_name.clone())
                })
                .cloned()
                .collect();
            if !items.is_empty() {
                hr(host::shell_context_menu(hwnd, &items, x, y))?;
                self.queue_refresh();
                unsafe {
                    SetTimer(Some(self.controller), REFRESH_TIMER, 350, None);
                }
            }
        } else {
            self.partition_menu(kind as i64 - PART as i64)?;
        }
        self.invalidate();
        Ok(())
    }
    fn tray_menu(&mut self) -> Result<()> {
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let lock = if self.config.layout_locked {
                "解锁布局"
            } else {
                "锁定布局"
            };
            let auto = if self.config.auto_start {
                "关闭开机自启"
            } else {
                "开启开机自启"
            };
            let mut menu = vec![
                (1, "打开设置"),
                (2, "添加新分区"),
                (3, "更新 Bing 壁纸"),
                (4, lock),
                (5, auto),
                (6, "刷新桌面文件"),
            ];
            if self.config.wallpaper.source == WallpaperSource::Video {
                menu.push((
                    8,
                    if self.config.wallpaper.video_paused {
                        "继续动态壁纸"
                    } else {
                        "暂停动态壁纸"
                    },
                ));
            }
            menu.push((7, "恢复系统图标并退出"));
            if let Some(id) = hr(host::show_menu(self.controller, p.x, p.y, &menu))? {
                match id {
                    1 => self.open_settings()?,
                    2 => {
                        self.settings_page = 1;
                        self.open_settings()?;
                    }
                    3 => {
                        self.stop_video_playback();
                        self.cancel_video_task();
                        self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
                        self.wallpaper_request = self.wallpaper_request.wrapping_add(1);
                        self.config.wallpaper.source = WallpaperSource::Bing;
                        self.config.save(&self.paths)?;
                        self.refresh_backdrop()?;
                        self.start_sync(true);
                    }
                    4 => {
                        self.config.layout_locked = !self.config.layout_locked;
                        self.config.save(&self.paths)?;
                    }
                    5 => {
                        let enabled = !self.config.auto_start;
                        if !self.no_autostart {
                            hr(host::set_autostart(enabled))?;
                        }
                        self.config.auto_start = enabled;
                        self.config.save(&self.paths)?;
                    }
                    6 => {
                        self.desktop = if let Some(dir) =
                            self.demo.as_ref().and_then(|d| d.desktop_dir.as_deref())
                        {
                            read_folder_items(dir)
                        } else {
                            hr(host::enumerate_desktop_items())?
                        };
                        self.refresh_files()?;
                        self.queue_refresh();
                    }
                    7 => {
                        PostQuitMessage(0);
                    }
                    8 => self.toggle_video_paused()?,
                    _ => {}
                }
            }
        }
        self.invalidate();
        Ok(())
    }
    fn sync_year(&mut self) {
        if self.preview || self.offline {
            return;
        }
        let tx = self.sender.clone();
        let db = self.paths.database.clone();
        let year = self.year;
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let r = (|| -> Result<String> {
                let mut s = Store::open(&db)?;
                let api = SyncService::new()?;
                api.sync_holidays(&mut s, year, false)?;
                api.sync_holidays(&mut s, year + 1, false)?;
                Ok(format!("{year} 年节假日已同步"))
            })();
            let _ = tx.send(match r {
                Ok(s) => WorkResult::Synced(s),
                Err(e) => WorkResult::Failed(format!("节假日：{e:#}")),
            });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }
    fn start_sync(&mut self, force: bool) {
        if self.offline {
            self.status = "离线模式：继续使用本地缓存".into();
            return;
        }
        if self.syncing {
            return;
        }
        self.syncing = true;
        self.status = "正在后台更新，离线缓存仍可使用…".into();
        let tx = self.sender.clone();
        let paths = self.paths.clone();
        let cfg = self.config.clone();
        let wallpaper_request = self.wallpaper_request;
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = (|| -> Result<()> {
                let api = SyncService::new()?;
                let mut s = Store::open(&paths.database)?;
                match api.sync_current_holidays(&mut s, force) {
                    Ok(reports) => {
                        let failed = reports.iter().any(|report| report.status == "error");
                        let message = reports
                            .into_iter()
                            .map(|report| format!("{}年：{}", report.year, report.message))
                            .collect::<Vec<_>>()
                            .join("；");
                        let _ = tx.send(if failed {
                            WorkResult::Failed(message)
                        } else {
                            WorkResult::Synced(message)
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkResult::Failed(format!(
                            "节假日暂未更新，继续使用缓存：{e:#}"
                        )));
                    }
                }
                if cfg.wallpaper.source == WallpaperSource::Bing
                    && (force || cfg.wallpaper.auto_update)
                {
                    let images = api.refresh_bing_history(&paths, &cfg.wallpaper.market, force)?;
                    if let Some(first) = images.first() {
                        let path = api.download_bing(&paths, first)?;
                        let _ = tx.send(WorkResult::Wallpaper(wallpaper_request, path, images));
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                let _ = tx.send(WorkResult::Failed(format!(
                    "壁纸暂未更新，继续使用缓存：{e:#}"
                )));
            }
            let _ = tx.send(WorkResult::SyncDone);
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }
    fn receive(&mut self) -> Result<()> {
        let mut desktop_changed = false;
        while let Ok(msg) = self.receiver.try_recv() {
            let video_only = matches!(
                &msg,
                WorkResult::VideoProgress(..)
                    | WorkResult::VideoTaskFinished(..)
                    | WorkResult::VideoThumbnail { .. }
                    | WorkResult::VideoProxyReady { .. }
            );
            match msg {
                WorkResult::DirectoryRefresh(items, folders, stale_refs, resolved_refs) => {
                    self.refresh_inflight = false;
                    self.desktop = items;
                    for (pid, paths) in stale_refs {
                        // A file may have been restored since the worker's snapshot.
                        // Recheck immediately before deleting only its local reference.
                        let paths = paths
                            .into_iter()
                            .filter(|path| {
                                !self.desktop.iter().any(|item| item.parsing_name == *path)
                                    && !host::shell_item_exists(
                                        path,
                                        if path.starts_with("::") {
                                            None
                                        } else {
                                            Some(std::path::Path::new(path))
                                        },
                                    )
                            })
                            .collect::<Vec<_>>();
                        self.store.delete_items_by_paths(pid, &paths)?;
                        for path in paths {
                            self.selected.remove(&path);
                        }
                    }
                    self.folder_cache = folders;
                    self.resolved_refs = resolved_refs;
                    self.clear_icons();
                    self.refresh_files()?;
                    self.setup_file_watches()?;
                    if self.refresh_again {
                        self.refresh_again = false;
                        self.queue_refresh();
                    }
                }
                WorkResult::RefreshFailed(message) => {
                    self.refresh_inflight = false;
                    self.refresh_again = false;
                    self.fault(anyhow!(message));
                }
                WorkResult::Wallpaper(request, path, images) => {
                    if request != self.wallpaper_request {
                        continue;
                    }
                    if !images.is_empty() {
                        self.bing = images;
                    }
                    self.store
                        .set_state("bing_current_path", &path.to_string_lossy())?;
                    if self.config.wallpaper.source == WallpaperSource::Bing {
                        if let Some(image) = self.bing.first() {
                            self.store
                                .set_state("bing_current_date", &image.date.to_string())?;
                        }
                        self.apply_wallpaper(path)?;
                    }
                }
                WorkResult::Prepared(generation, source, path, image) => {
                    self.accept_prepared(generation, source, path, image)?
                }
                WorkResult::DecodeFailed(generation, source, message) => {
                    self.decode_running = false;
                    if generation == self.wallpaper_generation
                        && source == self.config.wallpaper.source
                    {
                        self.fault(anyhow!(message));
                    }
                    if std::mem::take(&mut self.decode_again) {
                        self.refresh_backdrop()?;
                    }
                }
                WorkResult::HistoryWallpaper(request, date, path) => {
                    if request == self.wallpaper_request
                        && self.config.wallpaper.source == WallpaperSource::Bing
                    {
                        self.store
                            .set_state("bing_current_date", &date.to_string())?;
                        self.apply_wallpaper(path)?;
                        self.status = format!("已应用 {} 壁纸", date);
                    }
                }
                WorkResult::Thumbnails(history, thumbnails) => {
                    self.settings_ui.thumbnails_loading = false;
                    if !history.is_empty() {
                        self.bing = history;
                    }
                    if let Some(i) = self.window(SETTINGS).and_then(|hwnd| self.pane_index(hwnd))
                        && let Some(canvas) = self.panes[i].canvas.as_mut()
                    {
                        for (key, image) in thumbnails {
                            canvas.register_thumbnail(&key, image)?;
                        }
                    }
                }
                WorkResult::VideoProgress(request, done, total) => {
                    if let Some(task) = self
                        .video
                        .task
                        .as_mut()
                        .filter(|task| task.request == request)
                    {
                        task.done = done;
                        task.total = total;
                    }
                }
                WorkResult::VideoTaskFinished(request, result) => {
                    self.accept_video_task(request, result)?;
                }
                WorkResult::VideoProxyReady {
                    generation,
                    source,
                    proxy,
                } => {
                    self.accept_video_proxy(generation, source, proxy)?;
                }
                WorkResult::VideoThumbnail {
                    epoch,
                    id,
                    image,
                    prefetched,
                    error,
                } => {
                    self.accept_video_thumbnail(epoch, id, image, prefetched, error)?;
                }
                WorkResult::Synced(message) => self.status = message,
                WorkResult::SyncDone => self.syncing = false,
                WorkResult::Failed(message) => {
                    log(&self.paths, &message);
                    self.status = message;
                }
            }
            desktop_changed |= !video_only;
        }
        if desktop_changed {
            self.invalidate();
        } else {
            self.invalidate_video_settings();
        }
        Ok(())
    }
    fn clear_icons(&mut self) {
        for pane in &mut self.panes {
            if let Some(canvas) = pane.canvas.as_mut() {
                canvas.clear_icon_cache();
            }
        }
        self.icons.clear();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        unsafe {
            let cs = &*(l.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
    }
    let ptr = APP.with(|p| p.get());
    if ptr.is_null() || unsafe { (*ptr).quit } {
        return unsafe { DefWindowProcW(hwnd, msg, w, l) };
    }
    if let Some(result) = host::forward_shell_menu_message(msg, w, l) {
        return result;
    }
    if msg == EXPORT_DRAG {
        let pending = unsafe { (&mut *ptr).pending_export.take() };
        if let Some((owner, items)) = pending {
            unsafe {
                (&mut *ptr).exporting_items = items.clone();
            }
            let result = hr(host::shell_drag_items(owner, &items));
            let app = unsafe { &mut *ptr };
            app.exporting_items.clear();
            if let Err(error) = result {
                app.fault(error);
            }
            app.queue_refresh();
        }
        return LRESULT(0);
    }
    let app = unsafe { &mut *ptr };
    let kind = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let result: Result<Option<LRESULT>> = (|| {
        unsafe {
            match msg {
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    BeginPaint(hwnd, &mut ps);
                    let draw = app.redraw(hwnd);
                    let _ = EndPaint(hwnd, &ps);
                    draw?;
                    return Ok(Some(LRESULT(0)));
                }
                WM_ERASEBKGND => {
                    if kind == SETTINGS || kind == MEMO || kind == COUNTDOWN_EDITOR {
                        let brush = if kind == SETTINGS {
                            app.settings_bg_brush
                        } else {
                            app.memo_edit_brush
                        };
                        if !brush.is_invalid() {
                            let _ = FillRect(HDC(w.0 as *mut _), &client(hwnd), brush);
                        }
                    }
                    return Ok(Some(LRESULT(1)));
                }
                WM_SIZE => {
                    if let Some(i) = app.pane_index(hwnd) {
                        let r = client(hwnd);
                        if let Some(c) = app.panes[i].canvas.as_mut() {
                            c.resize(r.right.max(1) as u32, r.bottom.max(1) as u32)?;
                        }
                    }
                    if kind == BG {
                        app.video_background_resized()?;
                    } else if kind == SETTINGS {
                        app.build_settings()?;
                    } else if kind == MEMO {
                        app.layout_memo_controls()?;
                    } else if kind == COUNTDOWN_EDITOR {
                        app.layout_countdown_editor()?;
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                WM_DPICHANGED => {
                    let dpi = (w.0 as u16) as f32;
                    if let Some(i) = app.pane_index(hwnd)
                        && let Some(c) = app.panes[i].canvas.as_mut()
                    {
                        c.set_dpi(if kind == MEMO || kind == COUNTDOWN_EDITOR {
                            app.dpi * 96.
                        } else {
                            dpi
                        });
                    }
                    if kind == SETTINGS || kind == MEMO || kind == COUNTDOWN_EDITOR {
                        let suggested = &*(l.0 as *const RECT);
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            suggested.left,
                            suggested.top,
                            suggested.right - suggested.left,
                            suggested.bottom - suggested.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    if kind == SETTINGS {
                        app.build_settings()?;
                    } else if kind == MEMO {
                        app.save_memo()?;
                        if let Some(date) = app.memo_date {
                            let day = app.store.day(date)?;
                            app.build_memo(hwnd, &day)?;
                        }
                    } else if kind == COUNTDOWN_EDITOR {
                        app.layout_countdown_editor()?;
                    }
                }
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                    let (px, py) = xy(l);
                    let scale = if kind == SETTINGS {
                        windows_dpi(hwnd)
                    } else {
                        app.dpi
                    };
                    let (x, y) = (px / scale, py / scale);
                    if kind >= PART {
                        app.partition_down(hwnd, x, y, msg == WM_LBUTTONDBLCLK)?;
                        if app.partition_dragging() {
                            SetCapture(hwnd);
                        }
                    } else if kind == DIV && !app.config.layout_locked {
                        app.begin_split_preview();
                        app.split_dragging = true;
                        SetCapture(hwnd);
                    } else if kind == MEMO && app.memo_down(hwnd, x, y)? {
                        // The memo owns capture until the drag/resize gesture ends.
                    } else {
                        if kind == SETTINGS || kind == MEMO || kind == COUNTDOWN_EDITOR {
                            let _ = SetFocus(Some(hwnd));
                        }
                        app.click(hwnd, x, y, msg == WM_LBUTTONDBLCLK)?;
                        if kind == SETTINGS && app.settings_ui.dragging() {
                            SetCapture(hwnd);
                            app.settings_pointer(x, y, true)?;
                        }
                    }
                }
                WM_MOUSEMOVE => {
                    let (px, py) = xy(l);
                    let scale = if kind == SETTINGS {
                        windows_dpi(hwnd)
                    } else {
                        app.dpi
                    };
                    let (x, y) = (px / scale, py / scale);
                    if let Some(i) = app.pane_index(hwnd) {
                        let old = app.panes[i].hovered.clone();
                        app.panes[i].mouse = (x, y);
                        app.panes[i].hovered = app.panes[i]
                            .hits
                            .iter()
                            .rev()
                            .find(|h| contains(h.rect, x, y))
                            .map(|h| h.action.clone());
                        if app.panes[i].hovered != old {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    track_mouse_leave(hwnd);
                    if app.split_dragging {
                        let mut point = POINT::default();
                        GetCursorPos(&mut point)?;
                        app.apply_split_live(
                            (point.x - app.monitor.work_rect.left) as f32
                                / app.monitor.work_rect.width() as f32,
                        )?;
                    } else if kind >= PART {
                        app.partition_move(hwnd, x, y)?;
                    } else if kind == SETTINGS {
                        app.settings_pointer(x, y, app.settings_ui.dragging())?;
                    } else if kind == MEMO {
                        app.memo_move(hwnd)?;
                    }
                }
                WM_MOUSELEAVE => {
                    if let Some(i) = app.pane_index(hwnd) {
                        app.panes[i].hovered = None;
                        app.panes[i].mouse = (-1., -1.);
                    }
                    if kind >= PART {
                        app.partition_leave(hwnd);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                WM_SETCURSOR if kind >= PART || kind == DIV => {
                    let mut point = POINT::default();
                    GetCursorPos(&mut point)?;
                    let _ = ScreenToClient(hwnd, &mut point);
                    let cursor = if kind == DIV && !app.config.layout_locked {
                        CursorKind::SizeWE
                    } else if kind >= PART {
                        app.partition_cursor(
                            hwnd,
                            point.x as f32 / app.dpi,
                            point.y as f32 / app.dpi,
                        )
                    } else {
                        CursorKind::Arrow
                    };
                    set_cursor_kind(cursor);
                    return Ok(Some(LRESULT(1)));
                }
                WM_SETCURSOR if kind == MEMO => {
                    if !app.memo_dragging() && HWND(w.0 as *mut _) != hwnd {
                        return Ok(None);
                    }
                    let mut point = POINT::default();
                    GetCursorPos(&mut point)?;
                    let _ = ScreenToClient(hwnd, &mut point);
                    set_cursor_kind(app.memo_cursor(
                        hwnd,
                        point.x as f32 / app.dpi,
                        point.y as f32 / app.dpi,
                    ));
                    return Ok(Some(LRESULT(1)));
                }
                WM_SETCURSOR
                    if kind == SETTINGS || kind == COUNTDOWN || kind == COUNTDOWN_EDITOR =>
                {
                    if !app.memo_dragging() && HWND(w.0 as *mut _) != hwnd {
                        return Ok(None);
                    }
                    let mut point = POINT::default();
                    GetCursorPos(&mut point)?;
                    let _ = ScreenToClient(hwnd, &mut point);
                    let cursor = if let Some(i) = app.pane_index(hwnd) {
                        let scale = if kind == SETTINGS {
                            windows_dpi(hwnd)
                        } else {
                            app.dpi
                        };
                        if app.panes[i].hits.iter().any(|hit| {
                            contains(hit.rect, point.x as f32 / scale, point.y as f32 / scale)
                        }) {
                            CursorKind::Hand
                        } else {
                            CursorKind::Arrow
                        }
                    } else {
                        CursorKind::Arrow
                    };
                    set_cursor_kind(cursor);
                    return Ok(Some(LRESULT(1)));
                }
                WM_LBUTTONUP => {
                    if app.split_dragging {
                        app.split_dragging = false;
                        app.persist_layout()?;
                    } else if app.partition_dragging() {
                        app.partition_up()?;
                    } else if kind == MEMO && app.memo_dragging() {
                        app.memo_up(hwnd)?;
                    }
                    if kind == SETTINGS {
                        app.settings_release()?;
                    }
                    let _ = ReleaseCapture();
                }
                WM_MOUSEWHEEL => {
                    let delta = (w.0 >> 16) as u16 as i16 as f32;
                    if kind >= PART {
                        app.partition_wheel(hwnd, delta)?;
                    } else if kind == CAL {
                        app.calendar_wheel(delta)?;
                    } else if kind == MEMO {
                        app.memo_wheel(delta)?;
                    } else if kind == COUNTDOWN {
                        app.countdown_wheel(delta)?;
                    } else if kind == COUNTDOWN_EDITOR {
                        app.countdown_editor_wheel(delta)?;
                    } else if kind == SETTINGS {
                        let (x, y) = xy(l);
                        let mut point = POINT {
                            x: x as i32,
                            y: y as i32,
                        };
                        let _ = ScreenToClient(hwnd, &mut point);
                        let scale = windows_dpi(hwnd);
                        app.settings_wheel(point.x as f32 / scale, point.y as f32 / scale, delta)?;
                    }
                    return Ok(Some(LRESULT(0)));
                }
                WM_CONTEXTMENU => {
                    let (x, y) = xy(l);
                    app.context_menu(hwnd, x as i32, y as i32)?;
                }
                WM_COMMAND => {
                    let id = (w.0 & 0xffff) as u32;
                    let notification = ((w.0 >> 16) & 0xffff) as u32;
                    if kind == SETTINGS {
                        app.settings_edit(id, notification)?;
                    } else if kind == MEMO {
                        app.memo_edit(id, notification)?;
                    } else if kind == COUNTDOWN_EDITOR {
                        app.countdown_edit(id, notification)?;
                    }
                }
                WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC
                    if kind == SETTINGS || kind == MEMO || kind == COUNTDOWN_EDITOR =>
                {
                    let theme = app.theme();
                    let dc = HDC(w.0 as *mut _);
                    SetBkMode(dc, OPAQUE);
                    SetTextColor(
                        dc,
                        COLORREF(if kind == MEMO || kind == COUNTDOWN_EDITOR {
                            theme.memo_edit_text_rgb
                        } else {
                            theme.edit_text_rgb
                        }),
                    );
                    SetBkColor(
                        dc,
                        COLORREF(if kind == MEMO || kind == COUNTDOWN_EDITOR {
                            theme.memo_edit_bg_rgb
                        } else {
                            theme.edit_bg_rgb
                        }),
                    );
                    return Ok(Some(LRESULT(if kind == MEMO || kind == COUNTDOWN_EDITOR {
                        app.memo_edit_brush.0 as isize
                    } else {
                        app.edit_brush.0 as isize
                    })));
                }
                WM_GETMINMAXINFO if kind == SETTINGS => {
                    let size = &mut *(l.0 as *mut MINMAXINFO);
                    let scale = windows_dpi(hwnd);
                    size.ptMinTrackSize = POINT {
                        x: (720. * scale) as i32,
                        y: (500. * scale) as i32,
                    };
                    return Ok(Some(LRESULT(0)));
                }
                WM_SETTINGCHANGE if hwnd == app.controller => {
                    let dark = host::system_uses_dark_theme();
                    if dark != app.system_dark {
                        app.system_dark = dark;
                        app.refresh_theme();
                    }
                    if w.0 == 0x14 && app.config.wallpaper.source == WallpaperSource::System {
                        app.refresh_backdrop()?;
                    }
                }
                WM_CLOSE => {
                    if kind == MEMO {
                        app.open_memo(None)?;
                    } else if kind == COUNTDOWN_EDITOR {
                        app.close_countdown_editor();
                    } else if kind == SETTINGS {
                        app.destroy_settings();
                    } else {
                        PostQuitMessage(0);
                    }
                    return Ok(Some(LRESULT(0)));
                }
                WM_ACTIVATE => {
                    if kind == MEMO
                        && (w.0 & 0xffff) == WA_INACTIVE as usize
                        && !app.memo_pinned
                        && !app.memo_ui.modal_open
                    {
                        // Activation messages are synchronous. Destroying the memo
                        // here can reenter focus/activation handling with stale HWNDs.
                        let _ = PostMessageW(
                            Some(app.controller),
                            CLOSE_MEMO,
                            WPARAM(hwnd.0 as usize),
                            LPARAM(0),
                        );
                        return Ok(Some(LRESULT(0)));
                    }
                }
                CLOSE_MEMO if hwnd == app.controller => {
                    let expected = HWND(w.0 as *mut _);
                    if app.memo_can_autoclose(expected) {
                        app.open_memo(None)?;
                    }
                    return Ok(Some(LRESULT(0)));
                }
                WM_KEYDOWN => {
                    if kind == SETTINGS {
                        app.settings_key(w.0, GetKeyState(VK_SHIFT.0 as i32) < 0)?;
                        return Ok(Some(LRESULT(0)));
                    }
                    if w.0 == VK_ESCAPE.0 as usize && kind >= PART {
                        app.cancel_partition_drag();
                        let _ = ReleaseCapture();
                        return Ok(Some(LRESULT(0)));
                    }
                    if w.0 == VK_ESCAPE.0 as usize && kind == MEMO && !app.ime {
                        app.memo_escape()?;
                        return Ok(Some(LRESULT(0)));
                    }
                    if w.0 == VK_ESCAPE.0 as usize && kind == COUNTDOWN_EDITOR {
                        app.countdown_editor_escape()?;
                        return Ok(Some(LRESULT(0)));
                    }
                }
                WM_TIMER => {
                    if hwnd == app.controller {
                        let _ = KillTimer(Some(hwnd), w.0);
                        match w.0 {
                            99 => PostQuitMessage(0),
                            CLOCK_TIMER => {
                                let today = Local::now().date_naive();
                                if today != app.last_day {
                                    app.last_day = today;
                                    app.invalidate();
                                    if !app.preview {
                                        app.start_sync(false);
                                    }
                                }
                                app.schedule_midnight();
                            }
                            REFRESH_TIMER => app.queue_refresh(),
                            VIDEO_OCCLUSION_TIMER => app.refresh_video_pause(),
                            VIDEO_DIAGNOSTIC_TIMER => app.video_diagnostics_tick(),
                            DESKTOP_CLEANUP_TIMER => {
                                if !app.preview
                                    && app.takeover.as_ref().is_some_and(|lease| lease.is_active())
                                    && !app.partition_dragging()
                                    && !app.split_dragging
                                {
                                    if let Some(desktop) = &app.host {
                                        desktop.flush_desktop_icons_surface();
                                    }
                                    for pane in app.panes.iter().filter(|pane| {
                                        pane.kind != SETTINGS
                                            && pane.kind != MEMO
                                            && pane.kind != COUNTDOWN_EDITOR
                                    }) {
                                        app.invalidate_hwnd(pane.hwnd);
                                    }
                                }
                            }
                            UI_TIMER => {
                                let partition_active = app.partition_tick();
                                let memo_active = app.memo_tick()?;
                                if partition_active || memo_active {
                                    app.ensure_ui_timer();
                                }
                            }
                            HOST_TIMER => {
                                if let Err(error) = app.rebuild_panes() {
                                    app.fault(error);
                                    app.schedule_host_retry();
                                    if app.host_retries >= 5 && app.window(SETTINGS).is_none() {
                                        app.open_settings()?;
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else if kind == MEMO && w.0 == 2 {
                        let _ = KillTimer(Some(hwnd), 2);
                        app.save_memo()?;
                    }
                }
                TRAY => {
                    let event = (l.0 as u32) & 0xffff;
                    match event {
                        WM_LBUTTONUP | WM_LBUTTONDBLCLK | windows::Win32::UI::Shell::NIN_SELECT => {
                            app.open_settings()?
                        }
                        WM_RBUTTONUP | WM_CONTEXTMENU => app.tray_menu()?,
                        _ => {}
                    }
                }
                WORK => app.receive()?,
                VIDEO_FRAME => {
                    if hwnd == app.controller {
                        app.receive_video_frame(w.0 as u64)?;
                    }
                }
                host::WM_WTSSESSION_CHANGE_MSG => {
                    if hwnd == app.controller {
                        match w.0 {
                            host::WTS_SESSION_LOCK_EVENT => app.video.locked = true,
                            host::WTS_SESSION_UNLOCK_EVENT => app.video.locked = false,
                            _ => {}
                        }
                        app.refresh_video_pause();
                        app.invalidate_video_settings();
                    }
                }
                SHELL_CHANGED => {
                    use windows::Win32::UI::Shell::*;
                    let locked =
                        SHChangeNotification_Lock(HANDLE(w.0 as *mut _), l.0 as u32, None, None);
                    if !locked.is_invalid() {
                        let _ = SHChangeNotification_Unlock(locked);
                    }
                    SetTimer(Some(app.controller), REFRESH_TIMER, 250, None);
                }
                WM_TIMECHANGE => {
                    if hwnd == app.controller {
                        app.schedule_midnight();
                        let today = Local::now().date_naive();
                        if today != app.last_day {
                            app.last_day = today;
                            app.invalidate();
                        }
                    }
                }
                WM_DISPLAYCHANGE => {
                    if hwnd == app.controller {
                        app.schedule_host_retry();
                    }
                }
                WM_POWERBROADCAST => {
                    if hwnd == app.controller && (w.0 == 7 || w.0 == 18) {
                        app.schedule_midnight();
                        app.schedule_host_retry();
                    }
                }
                WM_CANCELMODE | WM_CAPTURECHANGED => {
                    app.cancel_partition_drag();
                    app.cancel_memo_drag();
                    if app.split_dragging {
                        app.split_dragging = false;
                        app.persist_layout()?;
                    }
                    if kind == SETTINGS
                        && (app.settings_ui.dragging() || app.split_baseline.is_some())
                    {
                        app.settings_release()?;
                    }
                    if !app.split_dragging && !app.settings_ui.dragging() {
                        app.split_baseline = None;
                    }
                }
                _ => {
                    if msg == WM_APP + 20 {
                        app.settings_edit(w.0 as u32, if l.0 == 1 { 0x10000 } else { 0x10001 })?;
                    } else if msg == WM_APP + 21 {
                        app.settings_key(w.0, l.0 != 0)?;
                    } else if msg == WM_APP + 12 {
                        app.open_settings()?;
                    } else if msg == WM_APP + 13 {
                        if !app.ime {
                            app.flush_memo()?;
                            if let Some(date) = app.pending_date.take() {
                                app.open_memo(date)?;
                            }
                        }
                    } else if hwnd == app.controller
                        && msg == RegisterWindowMessageW(w!("TaskbarCreated"))
                    {
                        if let Some(tray) = app.tray.as_mut() {
                            hr(tray.readd())?;
                        } else {
                            let icon = app_icon();
                            app.tray = Some(hr(host::TrayIcon::new(
                                app.controller,
                                1,
                                TRAY,
                                icon,
                                "DeskWeave · 桌面分区与日历壁纸",
                            ))?);
                        }
                        app.clear_file_watches();
                        app.schedule_host_retry();
                    }
                }
            }
        }
        Ok(None)
    })();
    match result {
        Ok(Some(r)) => r,
        Err(e) => {
            let message = format!("{e:#}");
            log(
                &app.paths,
                &format!("window_message={msg:#x} pane={kind} error={message}"),
            );
            app.fault(e);
            if msg == WM_PAINT {
                if app.window(SETTINGS).is_none() {
                    let _ = app.open_settings();
                }
            } else if msg != WORK && msg != WM_TIMER && msg != VIDEO_FRAME {
                error_box(&message);
            }
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn demo_path_alias_masks_case_insensitive_prefixes_only() {
        let demo = DemoOptions {
            path_aliases: vec![(
                r"C:\Temp\Demo-Project".into(),
                r"C:\Users\Demo\Documents\Projects".into(),
            )],
            ..Default::default()
        };
        assert_eq!(
            demo.display_path(r"c:/temp/demo-project/sub/spec.md"),
            r"C:\Users\Demo\Documents\Projects\sub\spec.md"
        );
        assert_eq!(
            demo.display_path(r"C:\Temp\Demo-Project"),
            r"C:\Users\Demo\Documents\Projects"
        );
        assert_eq!(
            demo.display_path(r"C:\Temp\Demo-Project-Other\a.txt"),
            r"C:\Temp\Demo-Project-Other\a.txt"
        );
    }

    #[test]
    fn category_order_keeps_system_apps_folders_and_files_stable() {
        let item = |name: &str, category| host::ShellItem {
            parsing_name: name.into(),
            display_name: name.into(),
            file_path: None,
            category,
        };
        let mut items = [
            item("a.txt", host::ShellItemCategory::File),
            item("Z folder", host::ShellItemCategory::Folder),
            item("b.exe", host::ShellItemCategory::Executable),
            item("This PC", host::ShellItemCategory::SystemShortcut),
            item("Alpha.EXE", host::ShellItemCategory::Executable),
        ];
        items.sort_by(compare_shell_items);
        assert_eq!(
            items
                .iter()
                .map(|item| item.display_name.as_str())
                .collect::<Vec<_>>(),
            ["This PC", "Alpha.EXE", "b.exe", "Z folder", "a.txt"]
        );
    }

    #[test]
    fn folder_items_include_files_and_subfolders_with_stable_names_and_paths() -> Result<()> {
        let directory = TestDirectory(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target")
                .join(format!(
                    "folder-partition-中文-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_nanos()
                )),
        );
        std::fs::create_dir_all(&directory.0)?;
        for name in ["z-last.txt", "b.TXT", "Alpha.txt", "中文 文件.txt"] {
            std::fs::write(directory.0.join(name), b"folder partition regression")?;
        }
        std::fs::create_dir(directory.0.join("资料夹"))?;
        let items = read_folder_items(&directory.0);
        let names: Vec<_> = items
            .iter()
            .map(|item| item.display_name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "资料夹",
                "Alpha.txt",
                "b.TXT",
                "z-last.txt",
                "中文 文件.txt"
            ]
        );
        for item in &items {
            let path = directory.0.join(&item.display_name);
            assert_eq!(item.file_path.as_ref(), Some(&path));
            assert_eq!(item.parsing_name, path.to_string_lossy());
            assert!(path.exists());
        }
        assert!(read_folder_items(&directory.0.join("不存在的目录")).is_empty());
        assert!(read_folder_items(&directory.0.join("Alpha.txt")).is_empty());

        // Manual/background refresh uses the same reader after filesystem changes.
        std::fs::remove_file(directory.0.join("b.TXT"))?;
        std::fs::write(directory.0.join("新文件.txt"), b"new")?;
        let refreshed = read_folder_items(&directory.0);
        assert_eq!(refreshed.len(), 5);
        assert!(!refreshed.iter().any(|item| item.display_name == "b.TXT"));
        assert!(
            refreshed
                .iter()
                .any(|item| item.display_name == "新文件.txt")
        );
        Ok(())
    }
}
