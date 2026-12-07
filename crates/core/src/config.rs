use anyhow::{Context, Result, bail};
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
            .join("bizhi");
        Ok(Self::at(root))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config: root.join("config.toml"),
            database: root.join("bizhi.db"),
            wallpapers: root.join("wallpapers"),
            root,
        }
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(self.wallpapers.join("bing").join("thumbs"))?;
        fs::create_dir_all(self.wallpapers.join("local"))?;
        Ok(())
    }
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
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScaleMode {
    #[default]
    Fill,
    Fit,
    Center,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WallpaperConfig {
    pub source: WallpaperSource,
    pub local_image: Option<PathBuf>,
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
        assert_eq!(config.left_ratio, 0.68);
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
}
