use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub root: PathBuf,
    pub config: PathBuf,
    pub database: PathBuf,
    pub wallpapers: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Result<Self> {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .context("找不到 LOCALAPPDATA，无法确定应用数据目录")?
            .join("DeskWeave");
        Ok(Self::at(root))
    }

    pub fn legacy_default_root() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("bizhi"))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config: root.join("config.toml"),
            database: root.join("deskweave.db"),
            wallpapers: root.join("wallpapers"),
            root,
        }
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(self.wallpapers.join("bing").join("thumbs"))?;
        fs::create_dir_all(self.wallpapers.join("local"))?;
        fs::create_dir_all(self.video_presets_dir())?;
        fs::create_dir_all(self.video_local_dir())?;
        fs::create_dir_all(self.video_thumbs_dir())?;
        fs::create_dir_all(self.video_optimized_dir())?;
        fs::create_dir_all(self.runtime_dir())?;
        Ok(())
    }

    pub fn videos_dir(&self) -> PathBuf {
        self.wallpapers.join("videos")
    }

    pub fn video_presets_dir(&self) -> PathBuf {
        self.videos_dir().join("presets")
    }

    pub fn video_local_dir(&self) -> PathBuf {
        self.videos_dir().join("local")
    }

    pub fn video_thumbs_dir(&self) -> PathBuf {
        self.videos_dir().join("thumbs")
    }

    pub fn video_optimized_dir(&self) -> PathBuf {
        self.videos_dir().join("optimized")
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }
}

/// Replace a Windows path prefix by components, never matching sibling names.
pub fn replace_path_prefix(path: &Path, old_root: &Path, new_root: &Path) -> Option<PathBuf> {
    let mut remaining = path.components();
    for expected in old_root.components() {
        let actual = remaining.next()?;
        if !actual
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.as_os_str().to_string_lossy())
        {
            return None;
        }
    }
    Some(new_root.join(remaining.as_path()))
}

/// Migrate an inactive legacy profile. The caller must hold the instance guards.
/// Each phase is idempotent so an interrupted rename resumes on the next launch.
pub fn migrate_legacy_dir(legacy_root: Option<&Path>, target_root: &Path) -> Result<()> {
    let has_any_data = |root: &Path| {
        ["deskweave.db", "bizhi.db", "config.toml"]
            .iter()
            .any(|name| root.join(name).exists())
    };
    if let Some(legacy) = legacy_root
        && legacy != target_root
        && legacy.is_dir()
        && has_any_data(legacy)
        && !has_any_data(target_root)
    {
        if target_root.exists() {
            fs::remove_dir(target_root)
                .context("DeskWeave 数据目录非空，已保留原目录，请确认后重试迁移")?;
        }
        if let Some(parent) = target_root.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(legacy, target_root)
            .context("迁移旧版数据目录失败；如果旧版 bizhi 仍在运行或目录被占用，请关闭后重试")?;
    }
    if target_root.join("bizhi.db").exists() && target_root.join("deskweave.db").exists() {
        bail!("数据目录同时存在 bizhi.db 与 deskweave.db，请手工确认保留的数据库文件");
    }
    // Sidecars precede the database: SQLite must never open the renamed DB
    // before the corresponding committed WAL has reached its new filename.
    for (old, new) in [
        ("bizhi.db-wal", "deskweave.db-wal"),
        ("bizhi.db-shm", "deskweave.db-shm"),
        ("bizhi.db", "deskweave.db"),
        ("bizhi.log", "deskweave.log"),
        ("bizhi.previous.log", "deskweave.previous.log"),
    ] {
        let source = target_root.join(old);
        let destination = target_root.join(new);
        if source.exists() && !destination.exists() {
            fs::rename(&source, &destination)
                .with_context(|| format!("迁移旧文件 {old} 失败，请关闭旧版程序后重试"))?;
        }
    }
    let paths = AppPaths::at(target_root);
    if let Some(old_root) = legacy_root
        && paths.config.is_file()
    {
        let mut config = AppConfig::load(&paths)?;
        let mut changed = false;
        if let Some(image) = &config.wallpaper.local_image
            && let Some(updated) = replace_path_prefix(image, old_root, target_root)
        {
            config.wallpaper.local_image = Some(updated);
            changed = true;
        }
        if let Some(video) = &config.wallpaper.video_path
            && let Some(updated) = replace_path_prefix(video, old_root, target_root)
        {
            config.wallpaper.video_path = Some(updated);
            changed = true;
        }
        if changed {
            config.save(&paths)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub left_ratio: f32,
    pub layout_locked: bool,
    pub theme_mode: ThemeMode,
    pub panel_opacity: f32,
    pub auto_start: bool,
    pub week_starts_monday: bool,
    pub show_lunar: bool,
    pub show_solar_terms: bool,
    pub show_festivals: bool,
    pub memo_width: Option<f32>,
    pub memo_height: Option<f32>,
    pub schedule: WorkScheduleConfig,
    pub color_labels: Vec<String>,
    pub wallpaper: WallpaperConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            left_ratio: 0.68,
            layout_locked: false,
            theme_mode: ThemeMode::System,
            panel_opacity: 0.78,
            auto_start: true,
            week_starts_monday: true,
            show_lunar: true,
            show_solar_terms: true,
            show_festivals: true,
            memo_width: None,
            memo_height: None,
            schedule: WorkScheduleConfig::default(),
            color_labels: [
                "重要",
                "截止日",
                "工作",
                "学习",
                "出差",
                "生活",
                "纪念日",
                "其他",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            wallpaper: WallpaperConfig::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkScheduleMode {
    #[default]
    DoubleWeekend,
    SingleSunday,
    BigSmallWeek,
    CustomMonthly,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkScheduleConfig {
    pub mode: WorkScheduleMode,
    /// ISO weekday: Monday is 1, Sunday is 7.
    pub rest_weekday: u8,
    pub alt_weekday: u8,
    /// Any date in the anchor week; weeks always start on Monday.
    pub anchor_date: String,
    pub anchor_is_off: bool,
}

impl Default for WorkScheduleConfig {
    fn default() -> Self {
        Self {
            mode: WorkScheduleMode::DoubleWeekend,
            rest_weekday: 7,
            alt_weekday: 6,
            anchor_date: "2026-01-03".into(),
            anchor_is_off: true,
        }
    }
}

impl WorkScheduleConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=7).contains(&self.rest_weekday)
            || !(1..=7).contains(&self.alt_weekday)
            || self.rest_weekday == self.alt_weekday
        {
            bail!("排班星期需要为 1 到 7，固定休息日与交替日不能相同");
        }
        let anchor =
            NaiveDate::parse_from_str(&self.anchor_date, "%Y-%m-%d").context("排班基准日期无效")?;
        if anchor.to_string() != self.anchor_date {
            bail!("排班基准日期需要为 YYYY-MM-DD 格式");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperSource {
    #[default]
    System,
    Local,
    Bing,
    Video,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScaleMode {
    #[default]
    Fill,
    Fit,
    Center,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoQualityMode {
    #[default]
    EcoQuality,
    #[serde(alias = "eco")]
    EcoSmooth,
    Balanced,
    High,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WallpaperConfig {
    pub source: WallpaperSource,
    pub local_image: Option<PathBuf>,
    pub video_path: Option<PathBuf>,
    pub video_preset_id: Option<String>,
    pub video_paused: bool,
    pub video_auto_pause: bool,
    #[serde(default)]
    pub video_quality: VideoQualityMode,
    pub scale_mode: ScaleMode,
    pub dim: f32,
    pub blur: f32,
    pub market: String,
    pub auto_update: bool,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            source: WallpaperSource::System,
            local_image: None,
            video_path: None,
            video_preset_id: None,
            video_paused: false,
            video_auto_pause: true,
            video_quality: VideoQualityMode::EcoQuality,
            scale_mode: ScaleMode::Fill,
            dim: 0.0,
            blur: 0.0,
            market: "zh-CN".into(),
            auto_update: true,
        }
    }
}

impl AppConfig {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        let recoverable = paths.config.with_extension("previous");
        let source = if paths.config.exists() {
            &paths.config
        } else if recoverable.exists() {
            &recoverable
        } else {
            return Ok(Self::default());
        };
        let text = fs::read_to_string(source).context("读取设置失败")?;
        let config: Self = toml::from_str(&text).context("设置文件格式无效，原文件已保留")?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self
            .memo_width
            .is_some_and(|width| !width.is_finite() || !(240.0..=900.0).contains(&width))
            || self
                .memo_height
                .is_some_and(|height| !height.is_finite() || !(260.0..=960.0).contains(&height))
        {
            bail!("备忘面板宽度需要为 240 到 900，高度需要为 260 到 960");
        }
        self.schedule.validate()?;
        if self.color_labels.len() != 8
            || self
                .color_labels
                .iter()
                .any(|label| label.trim().is_empty() || label.chars().count() > 32)
        {
            bail!("需要 8 个颜色名称，每个名称为 1 到 32 个字符");
        }
        if !self.left_ratio.is_finite() || !(0.20..=0.85).contains(&self.left_ratio) {
            bail!("左侧工作区比例必须在 20% 到 85% 之间");
        }
        if !self.panel_opacity.is_finite() || !(0.20..=1.0).contains(&self.panel_opacity) {
            bail!("卡片不透明度必须在 20% 到 100% 之间");
        }
        if !self.wallpaper.dim.is_finite() || !(0.0..=1.0).contains(&self.wallpaper.dim) {
            bail!("暗化值必须在 0 到 1 之间");
        }
        if !self.wallpaper.blur.is_finite() || !(0.0..=32.0).contains(&self.wallpaper.blur) {
            bail!("模糊值必须在 0 到 32 之间");
        }
        let market = self.wallpaper.market.as_bytes();
        if market.len() != 5
            || market[2] != b'-'
            || !market[..2].iter().all(|c| c.is_ascii_alphabetic())
            || !market[3..].iter().all(|c| c.is_ascii_alphabetic())
        {
            bail!("Bing 地区格式无效，应为 zh-CN 等地区码");
        }
        Ok(())
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        self.validate()?;
        paths.ensure()?;
        atomic_write(&paths.config, toml::to_string_pretty(self)?.as_bytes())
    }
}

/// Write a sibling temporary file before replacing the destination.
/// Keep a recoverable .previous file while replacing on Windows.
pub(crate) fn atomic_write(destination: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = destination.with_extension("pending");
    let previous = destination.with_extension("previous");
    {
        use std::io::Write;
        let mut output = fs::File::create(&temporary)?;
        output.write_all(bytes)?;
        output.sync_all()?;
    }
    if destination.exists() {
        if previous.exists() {
            fs::remove_file(&previous)?;
        }
        fs::rename(destination, &previous)?;
    }
    if let Err(error) = fs::rename(&temporary, destination) {
        if previous.exists() {
            let _ = fs::rename(&previous, destination);
        }
        return Err(error.into());
    }
    if previous.exists() {
        let _ = fs::remove_file(previous);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_desktop_contract() {
        let config = AppConfig::default();
        assert!(config.auto_start);
        assert!(config.show_festivals);
        assert_eq!(config.left_ratio, 0.68);
        assert_eq!(config.memo_width, None);
        assert_eq!(config.memo_height, None);
        assert_eq!(config.schedule, WorkScheduleConfig::default());
        assert!(config.validate().is_ok());
        assert_eq!(toml::from_str::<AppConfig>("").unwrap(), config);
    }

    #[test]
    fn legacy_config_retains_preferences_and_gets_theme_defaults() {
        let config: AppConfig = toml::from_str("left_ratio = 0.63\nauto_start = false\n").unwrap();
        assert_eq!(config.left_ratio, 0.63);
        assert!(!config.auto_start);
        assert_eq!(config.theme_mode, ThemeMode::System);
        assert_eq!(config.panel_opacity, 0.78);
        assert!(config.validate().is_ok());
        let roundtrip: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(roundtrip, config);
    }

    #[test]
    fn workspace_and_opacity_bounds_are_enforced() {
        for (ratio, accepted) in [(0.20, true), (0.85, true), (0.19, false), (0.86, false)] {
            let config = AppConfig {
                left_ratio: ratio,
                ..AppConfig::default()
            };
            assert_eq!(config.validate().is_ok(), accepted);
        }
        for (opacity, accepted) in [(0.20, true), (1.0, true), (0.19, false), (f32::NAN, false)] {
            let config = AppConfig {
                panel_opacity: opacity,
                ..AppConfig::default()
            };
            assert_eq!(config.validate().is_ok(), accepted);
        }
    }

    #[test]
    fn memo_size_defaults_roundtrip_and_validation() {
        let legacy: AppConfig = toml::from_str("show_lunar = false").unwrap();
        assert!(legacy.show_festivals);
        assert_eq!(legacy.memo_width, None);
        assert_eq!(legacy.memo_height, None);
        assert_eq!(legacy.schedule.mode, WorkScheduleMode::DoubleWeekend);
        for (width, height) in [(240.0, 260.0), (900.0, 960.0), (340.0, 390.0)] {
            let config = AppConfig {
                memo_width: Some(width),
                memo_height: Some(height),
                ..AppConfig::default()
            };
            assert!(config.validate().is_ok());
            let restored: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(restored, config);
        }
        for width in [239.0, 901.0, f32::NAN, f32::INFINITY] {
            assert!(
                AppConfig {
                    memo_width: Some(width),
                    ..AppConfig::default()
                }
                .validate()
                .is_err()
            );
        }
        for height in [259.0, 961.0, f32::NAN, f32::NEG_INFINITY] {
            assert!(
                AppConfig {
                    memo_height: Some(height),
                    ..AppConfig::default()
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn work_schedule_defaults_and_invalid_settings() {
        let default = WorkScheduleConfig::default();
        assert_eq!((default.rest_weekday, default.alt_weekday), (7, 6));
        assert_eq!(default.anchor_date, "2026-01-03");
        assert!(default.anchor_is_off);
        for mode in [
            WorkScheduleMode::DoubleWeekend,
            WorkScheduleMode::SingleSunday,
            WorkScheduleMode::BigSmallWeek,
            WorkScheduleMode::CustomMonthly,
        ] {
            let config = AppConfig {
                schedule: WorkScheduleConfig {
                    mode,
                    ..default.clone()
                },
                ..AppConfig::default()
            };
            assert!(config.validate().is_ok());
            assert_eq!(
                toml::from_str::<AppConfig>(&toml::to_string(&config).unwrap()).unwrap(),
                config
            );
        }
        for (rest, alternate) in [(0, 6), (8, 6), (7, 0), (7, 8), (6, 6)] {
            assert!(
                WorkScheduleConfig {
                    rest_weekday: rest,
                    alt_weekday: alternate,
                    ..default.clone()
                }
                .validate()
                .is_err()
            );
        }
        for anchor in ["2026-02-30", "2026-1-3", "not a date"] {
            assert!(
                WorkScheduleConfig {
                    anchor_date: anchor.into(),
                    ..default.clone()
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn invalid_values_do_not_enter_the_renderer() {
        let mut config = AppConfig {
            left_ratio: f32::NAN,
            ..AppConfig::default()
        };
        assert!(config.validate().is_err());
        config.left_ratio = 0.68;
        config.wallpaper.market = "zh-CN&idx=7".into();
        assert!(config.validate().is_err());
    }

    struct MigrationFixture(PathBuf);
    impl MigrationFixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let nonce = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "deskweave-migration-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn legacy(&self) -> PathBuf {
            self.0.join("bizhi")
        }
        fn target(&self) -> PathBuf {
            self.0.join("DeskWeave")
        }
    }
    impl Drop for MigrationFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn migration_fresh_install_has_no_side_effects() {
        let fixture = MigrationFixture::new();
        migrate_legacy_dir(Some(&fixture.legacy()), &fixture.target()).unwrap();
        assert!(!fixture.target().exists());
    }

    #[test]
    fn migration_moves_database_sidecars_logs_and_local_wallpaper() {
        let fixture = MigrationFixture::new();
        let old = fixture.legacy();
        let new = fixture.target();
        let paths = AppPaths::at(&old);
        let mut config = AppConfig::default();
        config.wallpaper.local_image = Some(old.join("wallpapers/local/sample.png"));
        config.save(&paths).unwrap();
        fs::write(config.wallpaper.local_image.as_ref().unwrap(), b"wallpaper").unwrap();
        for name in [
            "bizhi.db",
            "bizhi.db-wal",
            "bizhi.db-shm",
            "bizhi.log",
            "bizhi.previous.log",
        ] {
            fs::write(old.join(name), name).unwrap();
        }
        migrate_legacy_dir(Some(&old), &new).unwrap();
        assert!(!old.exists());
        for (a, b) in [
            ("bizhi.db", "deskweave.db"),
            ("bizhi.db-wal", "deskweave.db-wal"),
            ("bizhi.db-shm", "deskweave.db-shm"),
            ("bizhi.log", "deskweave.log"),
            ("bizhi.previous.log", "deskweave.previous.log"),
        ] {
            assert_eq!(fs::read_to_string(new.join(b)).unwrap(), a);
            assert!(!new.join(a).exists());
        }
        let updated = AppConfig::load(&AppPaths::at(&new)).unwrap();
        assert_eq!(
            updated.wallpaper.local_image,
            Some(new.join("wallpapers/local/sample.png"))
        );
        assert_eq!(
            fs::read(updated.wallpaper.local_image.unwrap()).unwrap(),
            b"wallpaper"
        );
        migrate_legacy_dir(Some(&old), &new).unwrap();
    }

    #[test]
    fn migration_resumes_after_directory_and_one_sidecar_were_moved() {
        let fixture = MigrationFixture::new();
        let old = fixture.legacy();
        let new = fixture.target();
        let mut config = AppConfig::default();
        config.wallpaper.local_image = Some(old.join("wallpapers/local/demo.png"));
        config.save(&AppPaths::at(&new)).unwrap();
        fs::write(new.join("bizhi.db"), b"database").unwrap();
        fs::write(new.join("deskweave.db-wal"), b"committed").unwrap();
        fs::write(new.join("bizhi.db-shm"), b"shared").unwrap();
        migrate_legacy_dir(Some(&old), &new).unwrap();
        assert_eq!(
            fs::read(new.join("deskweave.db-wal")).unwrap(),
            b"committed"
        );
        assert!(new.join("deskweave.db").is_file());
        assert!(new.join("deskweave.db-shm").is_file());
        assert_eq!(
            AppConfig::load(&AppPaths::at(&new))
                .unwrap()
                .wallpaper
                .local_image,
            Some(new.join("wallpapers/local/demo.png"))
        );
    }

    #[test]
    fn migration_refuses_mixed_databases_without_overwriting() {
        let fixture = MigrationFixture::new();
        let target = fixture.target();
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("bizhi.db"), b"old").unwrap();
        fs::write(target.join("deskweave.db"), b"new").unwrap();
        assert!(migrate_legacy_dir(None, &target).is_err());
        assert_eq!(fs::read(target.join("bizhi.db")).unwrap(), b"old");
        assert_eq!(fs::read(target.join("deskweave.db")).unwrap(), b"new");
    }

    #[test]
    fn migration_does_not_replace_existing_new_profile() {
        let fixture = MigrationFixture::new();
        let old = fixture.legacy();
        let new = fixture.target();
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("bizhi.db"), b"old").unwrap();
        fs::write(new.join("deskweave.db"), b"new").unwrap();
        migrate_legacy_dir(Some(&old), &new).unwrap();
        assert_eq!(fs::read(old.join("bizhi.db")).unwrap(), b"old");
        assert_eq!(fs::read(new.join("deskweave.db")).unwrap(), b"new");
    }

    #[test]
    fn migration_renames_custom_profile_in_place() {
        let fixture = MigrationFixture::new();
        fs::write(fixture.0.join("bizhi.db"), b"custom").unwrap();
        migrate_legacy_dir(None, &fixture.0).unwrap();
        assert!(!fixture.0.join("bizhi.db").exists());
        assert_eq!(fs::read(fixture.0.join("deskweave.db")).unwrap(), b"custom");
    }

    #[test]
    fn path_prefix_rewrite_matches_components_and_windows_case() {
        let old = Path::new(r"C:\Users\Demo\bizhi");
        let new = Path::new(r"C:\Users\Demo\DeskWeave");
        assert_eq!(
            replace_path_prefix(
                Path::new(r"c:/users/DEMO/bizhi/wallpapers/test.png"),
                old,
                new
            ),
            Some(new.join(r"wallpapers/test.png"))
        );
        assert!(
            replace_path_prefix(Path::new(r"C:\Users\Demo\bizhi-other\test.png"), old, new)
                .is_none()
        );
    }

    #[test]
    fn video_wallpaper_config_defaults_and_roundtrip() {
        let legacy: AppConfig = toml::from_str("[wallpaper]\nsource = \"bing\"\n").unwrap();
        assert_eq!(legacy.wallpaper.source, WallpaperSource::Bing);
        assert_eq!(legacy.wallpaper.video_path, None);
        assert_eq!(legacy.wallpaper.video_preset_id, None);
        assert!(!legacy.wallpaper.video_paused);
        assert!(legacy.wallpaper.video_auto_pause);
        assert_eq!(legacy.wallpaper.video_quality, VideoQualityMode::EcoQuality);
        let saved_eco: AppConfig =
            toml::from_str("[wallpaper]\nvideo_quality = \"eco\"\n").unwrap();
        assert_eq!(
            saved_eco.wallpaper.video_quality,
            VideoQualityMode::EcoSmooth
        );

        let mut config = AppConfig::default();
        config.wallpaper.source = WallpaperSource::Video;
        config.wallpaper.video_path = Some(PathBuf::from(r"C:\DeskWeave\wallpapers\videos\a.mov"));
        config.wallpaper.video_preset_id = Some("tahoe-day".into());
        config.wallpaper.video_paused = true;
        config.wallpaper.video_auto_pause = false;
        for mode in [
            VideoQualityMode::EcoQuality,
            VideoQualityMode::EcoSmooth,
            VideoQualityMode::Balanced,
            VideoQualityMode::High,
        ] {
            config.wallpaper.video_quality = mode;
            assert!(config.validate().is_ok());
            let roundtrip: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(roundtrip, config);
        }
    }
}
