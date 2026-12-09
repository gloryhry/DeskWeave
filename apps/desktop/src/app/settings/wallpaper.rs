use super::*;

const BING_CARD_H: f32 = 236.0;
const SOURCE_CARD_H: f32 = 82.0;
const EFFECT_CARD_H: f32 = 82.0;
const SCALE_CARD_H: f32 = 66.0;
const CARD_GAP: f32 = 12.0;
const WALLPAPER_TABS_H: f32 = 46.0;
const WALLPAPER_BOTTOM_PADDING: f32 = 24.0;
const VIDEO_RUNTIME_CARD_H: f32 = 100.0;
const VIDEO_STATUS_EXTRA_H: f32 = 34.0;
const VIDEO_GRID_H: f32 = 258.0;
const WIDE_CONTENT_WIDTH: f32 = 630.0;
const VIDEO_QUALITY_LABELS: [&str; 4] = ["节能画质", "节能流畅", "均衡", "原画"];

#[derive(Clone, Copy)]
struct VideoQualityLayout {
    title: R,
    switch: R,
    description: R,
}

impl VideoQualityLayout {
    fn new(x: f32, y: f32, right: f32, stacked: bool) -> Self {
        let switch = if stacked {
            rect(x + 18.0, y + 27.0, right - 18.0, y + 59.0)
        } else {
            rect(x + 108.0, y, right - 18.0, y + 32.0)
        };
        Self {
            title: rect(
                x + 18.0,
                y,
                if stacked { right - 18.0 } else { x + 98.0 },
                y + 24.0,
            ),
            switch,
            description: rect(
                x + 18.0,
                switch.bottom + 5.0,
                right - 18.0,
                switch.bottom + 27.0,
            ),
        }
    }
}

fn video_quality_description(mode: VideoQualityMode, compact: bool) -> &'static str {
    match (mode, compact) {
        (VideoQualityMode::EcoQuality, true) => "1080P · 10Hz 缓存 · 保留原片 · 目标 GPU ≤5%",
        (VideoQualityMode::EcoSmooth, true) => "720P · 20Hz 缓存 · 保留原片 · 目标 GPU ≤5%",
        (VideoQualityMode::EcoQuality, false) => {
            "1080P · 10Hz 低功耗缓存，优先清晰度，保留原 4K 文件（目标 GPU ≤5%）"
        }
        (VideoQualityMode::EcoSmooth, false) => {
            "720P · 20Hz 低功耗缓存，优先流畅度，保留原 4K 文件（目标 GPU ≤5%）"
        }
        (VideoQualityMode::Balanced, _) => "原片播放 · 最高 1080P · 30Hz",
        (VideoQualityMode::High, _) => "原片播放 · 原生分辨率 · 最高 60Hz",
    }
}

#[derive(Clone, Copy)]
struct VideoGalleryLayout {
    filter_columns: usize,
    grid_top: f32,
    height: f32,
}

impl VideoGalleryLayout {
    fn new(content_width: f32) -> Self {
        let filter_columns = if content_width >= WIDE_CONTENT_WIDTH {
            7
        } else {
            4
        };
        let filter_rows = 7_usize.div_ceil(filter_columns);
        let grid_top = 55.0 + filter_rows as f32 * 36.0;
        Self {
            filter_columns,
            grid_top,
            height: grid_top + VIDEO_GRID_H + 50.0,
        }
    }
}

#[derive(Clone, Copy)]
struct VideoSourcesLayout {
    runtime_banner: bool,
    controls_top: f32,
    controls_height: f32,
    quality_height: f32,
    stacked_quality: bool,
    gallery_top: f32,
    gallery: VideoGalleryLayout,
    height: f32,
}

impl VideoSourcesLayout {
    fn new(content_width: f32, runtime_banner: bool, transfer: bool) -> Self {
        let stacked_quality = content_width < WIDE_CONTENT_WIDTH;
        let quality_height = if stacked_quality { 94.0 } else { 66.0 };
        let controls_top = if runtime_banner {
            VIDEO_RUNTIME_CARD_H + CARD_GAP
        } else {
            0.0
        };
        let controls_height =
            180.0 + VIDEO_STATUS_EXTRA_H + quality_height + if transfer { 56.0 } else { 0.0 };
        let gallery_top = controls_top + controls_height + CARD_GAP;
        let gallery = VideoGalleryLayout::new(content_width);
        Self {
            runtime_banner,
            controls_top,
            controls_height,
            quality_height,
            stacked_quality,
            gallery_top,
            gallery,
            height: gallery_top + gallery.height + CARD_GAP,
        }
    }
}

#[derive(Clone, Copy)]
struct WallpaperSettingsLayout {
    video: VideoSourcesLayout,
    effects_top: f32,
    height: f32,
}

impl WallpaperSettingsLayout {
    fn new(content_width: f32, dynamic: bool, runtime_banner: bool, transfer: bool) -> Self {
        let video = VideoSourcesLayout::new(content_width, runtime_banner, transfer);
        let sources_height = if dynamic {
            video.height
        } else {
            BING_CARD_H + SOURCE_CARD_H + CARD_GAP * 2.0
        };
        let effects_top = WALLPAPER_TABS_H + sources_height;
        Self {
            video,
            effects_top,
            height: effects_top
                + SCALE_CARD_H
                + (EFFECT_CARD_H + CARD_GAP) * 2.0
                + WALLPAPER_BOTTOM_PADDING,
        }
    }
}

#[derive(Clone)]
struct VideoTile {
    name: String,
    preset_id: Option<String>,
    local_path: Option<PathBuf>,
    cached: bool,
}

fn video_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

impl App {
    fn wallpaper_settings_layout(&self) -> WallpaperSettingsLayout {
        let (x, _, right) = self.settings_origin();
        let dynamic = self
            .settings_ui
            .wallpaper_video
            .unwrap_or(self.config.wallpaper.source == WallpaperSource::Video);
        WallpaperSettingsLayout::new(
            right - x,
            dynamic,
            !self.video.runtime_available && crate::app::backdrop::embedded_ffmpeg_pack().is_none(),
            self.video.task.is_some(),
        )
    }

    pub(super) fn wallpaper_settings_content_height(&self) -> f32 {
        self.wallpaper_settings_layout().height
    }

    pub(super) fn draw_wallpaper_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        _width: f32,
    ) -> Result<f32> {
        let (x, y, _) = self.settings_origin();
        let dynamic = *self
            .settings_ui
            .wallpaper_video
            .get_or_insert(self.config.wallpaper.source == WallpaperSource::Video);
        for (tab, name, left) in [(false, "静态壁纸", x), (true, "动态视频", x + 134.0)] {
            self.settings_button(
                c,
                index,
                rect(left, y, left + 124.0, y + 34.0),
                SettingsButton {
                    label: name,
                    icon: Some(if tab { Glyph::Video } else { Glyph::Image }),
                    kind: if tab == dynamic {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Secondary
                    },
                },
                SettingsAction::WallpaperTab(tab),
                false,
            );
        }
        let layout = self.wallpaper_settings_layout();
        let source_top = y + WALLPAPER_TABS_H;
        if dynamic {
            self.settings_ui.bing_strip = R::default();
            self.draw_video_wallpaper_sources(c, index, source_top, layout.video)?;
        } else {
            self.settings_ui.video_grid = R::default();
            self.draw_static_wallpaper_sources(c, index, source_top)?;
        }
        self.draw_wallpaper_effects(c, index, y + layout.effects_top);
        Ok(layout.height)
    }

    fn draw_wallpaper_effects(&mut self, c: &mut Canvas, index: usize, y: f32) {
        let theme = self.theme();
        let (x, _, right) = self.settings_origin();
        card(c, &theme, rect(x, y, right, y + SCALE_CARD_H));
        label(
            c,
            "缩放方式",
            rect(x + 20.0, y + 16.0, right - 200.0, y + 48.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        let dropdown = rect(right - 188.0, y + 17.0, right - 18.0, y + 49.0);
        self.settings_ui.scale_dropdown_rect = dropdown;
        let name = match self.config.wallpaper.scale_mode {
            ScaleMode::Fill => "填充",
            ScaleMode::Fit => "适应",
            ScaleMode::Center => "居中",
        };
        widgets::draw_dropdown(
            c,
            &theme,
            dropdown,
            name,
            self.settings_state(index, &SettingsAction::ScaleDropdown, false),
        );
        self.settings_hit(index, dropdown, SettingsAction::ScaleDropdown);
        for (position, title, slider, amount, display) in [
            (
                0,
                "背景暗化",
                SettingsSlider::Dim,
                self.config.wallpaper.dim,
                format!("{}%", (self.config.wallpaper.dim * 100.0).round() as u32),
            ),
            (
                1,
                "背景模糊",
                SettingsSlider::Blur,
                self.config.wallpaper.blur / 32.0,
                format!("{:.0}", self.config.wallpaper.blur),
            ),
        ] {
            let top = y + SCALE_CARD_H + CARD_GAP + position as f32 * (EFFECT_CARD_H + CARD_GAP);
            card(c, &theme, rect(x, top, right, top + EFFECT_CARD_H));
            label(
                c,
                title,
                rect(x + 20.0, top + 12.0, right - 90.0, top + 37.0),
                13.0,
                FontWeight::Medium,
                theme.ink,
            );
            label(
                c,
                &display,
                rect(right - 78.0, top + 12.0, right - 20.0, top + 37.0),
                12.0,
                FontWeight::Medium,
                theme.muted,
            );
            self.settings_slider(
                c,
                index,
                rect(x + 20.0, top + 49.0, right - 20.0, top + 69.0),
                amount,
                slider,
            );
        }
    }

    fn draw_video_wallpaper_sources(
        &mut self,
        c: &mut Canvas,
        index: usize,
        start_y: f32,
        layout: VideoSourcesLayout,
    ) -> Result<()> {
        let theme = self.theme();
        let (x, _, right) = self.settings_origin();
        let mut y = start_y;
        if layout.runtime_banner {
            card(c, &theme, rect(x, y, right, y + VIDEO_RUNTIME_CARD_H));
            label(
                c,
                "尚未安装视频解码组件",
                rect(x + 18.0, y + 10.0, right - 18.0, y + 35.0),
                14.0,
                FontWeight::SemiBold,
                theme.ink,
            );
            label(
                c,
                "静态壁纸仍可使用；安装后支持 MOV / HEVC 等常见视频。",
                rect(x + 18.0, y + 35.0, right - 18.0, y + 57.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            self.settings_button(
                c,
                index,
                rect(x + 18.0, y + 61.0, x + 198.0, y + 91.0),
                SettingsButton {
                    label: "一键下载解码组件",
                    icon: Some(Glyph::Download),
                    kind: ButtonKind::Secondary,
                },
                SettingsAction::VideoRuntime,
                self.video_transferring() || self.offline,
            );
        }
        y = start_y + layout.controls_top;
        let transfer = self
            .video
            .task
            .as_ref()
            .map(|task| (task.title.clone(), task.done, task.total));
        card(c, &theme, rect(x, y, right, y + layout.controls_height));
        label(
            c,
            &self.video_name(),
            rect(x + 18.0, y + 12.0, right - 18.0, y + 38.0),
            14.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        wrapped(
            c,
            &self.video_status(),
            rect(x + 18.0, y + 39.0, right - 18.0, y + 95.0),
            11.0,
            theme.muted,
        );
        y += VIDEO_STATUS_EXTRA_H;
        self.settings_button(
            c,
            index,
            rect(x + 18.0, y + 68.0, x + 164.0, y + 102.0),
            SettingsButton {
                label: "选择本地视频",
                icon: Some(Glyph::Video),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::VideoLocal,
            self.video_transferring(),
        );
        let paused = self.config.wallpaper.video_paused;
        self.settings_button(
            c,
            index,
            rect(x + 174.0, y + 68.0, x + 266.0, y + 102.0),
            SettingsButton {
                label: if paused { "继续" } else { "暂停" },
                icon: Some(if paused { Glyph::Play } else { Glyph::Pause }),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::VideoPause,
            self.config.wallpaper.source != WallpaperSource::Video,
        );
        label(
            c,
            "遮挡桌面时自动暂停（锁屏始终暂停）",
            rect(x + 18.0, y + 109.0, right - 78.0, y + 135.0),
            12.0,
            FontWeight::Regular,
            theme.ink,
        );
        self.settings_toggle(
            c,
            index,
            rect(right - 64.0, y + 110.0, right - 20.0, y + 134.0),
            self.config.wallpaper.video_auto_pause,
            SettingsAction::VideoAutoPause,
            false,
        );
        self.draw_video_quality(c, index, y + 140.0, layout.stacked_quality);
        y += layout.quality_height;
        let summary = format!(
            "已缓存 {} 个视频 · {}",
            self.video.cache.file_count,
            video_bytes(self.video.cache.total_bytes)
        );
        label(
            c,
            &summary,
            rect(x + 18.0, y + 143.0, right - 183.0, y + 169.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_button(
            c,
            index,
            rect(right - 174.0, y + 140.0, right - 18.0, y + 172.0),
            SettingsButton {
                label: if self.settings_ui.video_clear_confirm {
                    "确认清理未使用缓存"
                } else {
                    "清理未使用缓存"
                },
                icon: Some(Glyph::Trash),
                kind: ButtonKind::Ghost,
            },
            if self.settings_ui.video_clear_confirm {
                SettingsAction::VideoClearConfirm
            } else {
                SettingsAction::VideoClear
            },
            self.video_transferring() || self.video.cache.unused_count == 0,
        );
        if let Some((title, done, total)) = transfer {
            let fraction = total
                .filter(|n| *n > 0)
                .map(|n| (done as f64 / n as f64).clamp(0.0, 1.0) as f32)
                .unwrap_or(0.0);
            let progress = if total.is_some() {
                format!("{title} · {:.0}%", fraction * 100.0)
            } else {
                format!("{title} · {}", video_bytes(done))
            };
            label(
                c,
                &progress,
                rect(x + 18.0, y + 179.0, right - 84.0, y + 203.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            self.settings_button(
                c,
                index,
                rect(right - 78.0, y + 177.0, right - 18.0, y + 207.0),
                SettingsButton {
                    label: "取消",
                    icon: None,
                    kind: ButtonKind::Ghost,
                },
                SettingsAction::VideoCancel,
                false,
            );
            c.round_rect(
                rect(x + 18.0, y + 214.0, right - 18.0, y + 220.0),
                3.0,
                theme.settings_control_bg,
            );
            if fraction > 0.0 {
                c.round_rect(
                    rect(
                        x + 18.0,
                        y + 214.0,
                        x + 18.0 + (right - x - 36.0) * fraction,
                        y + 220.0,
                    ),
                    3.0,
                    theme.accent,
                );
            }
        }
        self.draw_video_gallery(c, index, start_y + layout.gallery_top, layout.gallery);
        Ok(())
    }

    fn draw_video_quality(&mut self, c: &mut Canvas, index: usize, y: f32, stacked: bool) {
        let theme = self.theme();
        let (x, _, right) = self.settings_origin();
        let layout = VideoQualityLayout::new(x, y, right, stacked);
        label(
            c,
            "性能模式",
            layout.title,
            12.0,
            FontWeight::Regular,
            theme.ink,
        );
        let bounds = layout.switch;
        let modes = VIDEO_QUALITY_MODES;
        let active = modes
            .iter()
            .position(|mode| *mode == self.config.wallpaper.video_quality)
            .unwrap_or(0);
        let mut state = WidgetState::default();
        for (position, mode) in modes.iter().enumerate() {
            let action = SettingsAction::VideoQuality(*mode);
            let option_state = self.settings_state(index, &action, false);
            state.focused |= option_state.focused;
            let left = bounds.left + bounds.width() / modes.len() as f32 * position as f32;
            self.settings_hit(
                index,
                rect(
                    left,
                    bounds.top,
                    left + bounds.width() / modes.len() as f32,
                    bounds.bottom,
                ),
                action,
            );
        }
        widgets::draw_segmented_switch(c, &theme, bounds, &VIDEO_QUALITY_LABELS, active, state);
        label(
            c,
            video_quality_description(self.config.wallpaper.video_quality, stacked),
            layout.description,
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
    }

    fn video_gallery_tiles(&self) -> Vec<VideoTile> {
        let filter = self.settings_ui.video_filter;
        let category = filter
            .checked_sub(2)
            .and_then(|i| VideoCategory::ALL.get(i as usize).copied());
        let mut tiles: Vec<_> = video_catalog()
            .iter()
            .filter(|preset| {
                (filter != 1 || self.video.cached_ids.contains(&preset.id))
                    && category.is_none_or(|cat| preset.category == cat)
            })
            .map(|preset| VideoTile {
                name: preset.display_name.clone(),
                preset_id: Some(preset.id.clone()),
                local_path: None,
                cached: self.video.cached_ids.contains(&preset.id),
            })
            .collect();
        if filter <= 1 {
            tiles.extend(self.video.local_cache.iter().map(|(path, name)| VideoTile {
                name: name.clone(),
                preset_id: None,
                local_path: Some(path.clone()),
                cached: true,
            }));
        }
        tiles
    }

    fn draw_video_gallery(
        &mut self,
        c: &mut Canvas,
        index: usize,
        y: f32,
        layout: VideoGalleryLayout,
    ) {
        let theme = self.theme();
        let (x, _, right) = self.settings_origin();
        let columns = layout.filter_columns;
        let filter_width = (right - x - 36.0 - (columns - 1) as f32 * 6.0) / columns as f32;
        let grid_top = y + layout.grid_top;
        let grid = rect(x + 18.0, grid_top, right - 18.0, grid_top + VIDEO_GRID_H);
        card(c, &theme, rect(x, y, right, y + layout.height));
        label(
            c,
            "动态视频库",
            rect(x + 18.0, y + 10.0, right - 90.0, y + 36.0),
            15.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "Apple Aerials · 自动加载预览图，点击后再下载视频",
            rect(x + 18.0, y + 33.0, right - 18.0, y + 54.0),
            10.0,
            FontWeight::Regular,
            theme.muted,
        );
        for (filter, name) in ["全部", "已下载", "风景", "城市", "水下", "太空", "Mac 抽象"]
            .iter()
            .enumerate()
        {
            let left = x + 18.0 + (filter % columns) as f32 * (filter_width + 6.0);
            let top = y + 55.0 + (filter / columns) as f32 * 36.0;
            self.settings_button(
                c,
                index,
                rect(left, top, left + filter_width, top + 30.0),
                SettingsButton {
                    label: name,
                    icon: None,
                    kind: if self.settings_ui.video_filter == filter as u32 {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Ghost
                    },
                },
                SettingsAction::VideoFilter(filter as u32),
                false,
            );
        }
        let tiles = self.video_gallery_tiles();
        let step_y = 134.0;
        let rows = tiles.len().div_ceil(3);
        let max_scroll = (rows as f32 * step_y - 10.0 - grid.height()).max(0.0);
        self.settings_ui.video_grid = grid;
        self.settings_ui.video_grid_max_scroll = max_scroll;
        self.settings_ui.video_scroll = self.settings_ui.video_scroll.clamp(0.0, max_scroll);
        let tile_w = (grid.width() - 20.0) / 3.0;
        let viewport = self.settings_ui.viewport;
        let mut visible = Vec::new();
        let mut nearby = Vec::new();
        let mut prefetch = Vec::new();
        c.push_clip(grid);
        if tiles.is_empty() {
            wrapped(
                c,
                "暂无已下载的视频。选择预设视频下载，或导入本地视频。",
                grid.inset(18.0),
                12.0,
                theme.muted,
            );
        }
        for (position, tile) in tiles.iter().enumerate() {
            let left = grid.left + (position % 3) as f32 * (tile_w + 10.0);
            let top = grid.top + (position / 3) as f32 * step_y - self.settings_ui.video_scroll;
            let bounds = rect(left, top, left + tile_w, top + 124.0);
            let is_visible = bounds.bottom > grid.top
                && bounds.top < grid.bottom
                && bounds.bottom > viewport.top
                && bounds.top < viewport.bottom;
            if let Some(id) = &tile.preset_id {
                if is_visible {
                    visible.push(id.clone());
                } else if bounds.bottom >= grid.top - step_y * 2.0
                    && bounds.top <= grid.bottom + step_y * 2.0
                {
                    nearby.push(id.clone());
                } else {
                    prefetch.push(id.clone());
                }
            }
            if !is_visible {
                continue;
            }
            let current = self.config.wallpaper.source == WallpaperSource::Video
                && match &tile.preset_id {
                    Some(id) => self.config.wallpaper.video_preset_id.as_ref() == Some(id),
                    None => self.config.wallpaper.video_path == tile.local_path,
                };
            let action = match &tile.preset_id {
                Some(id) => SettingsAction::VideoPreset(id.clone()),
                None => SettingsAction::VideoLocalSelect(
                    tile.local_path.clone().expect("local video path"),
                ),
            };
            let state = self.settings_state(index, &action, self.video_transferring());
            c.round_rect(bounds, 7.0, theme.settings_control_bg);
            let image_bounds = rect(left, top, left + tile_w, top + 95.0);
            let painted = tile
                .preset_id
                .as_ref()
                .is_some_and(|id| c.draw_thumbnail(&format!("video:{id}"), image_bounds, 7.0));
            if !painted {
                if let Some(id) = &tile.preset_id {
                    self.video_thumbnail_missing(id);
                }
                c.glyph(
                    Glyph::Video,
                    rect(
                        left + tile_w / 2.0 - 15.0,
                        top + 25.0,
                        left + tile_w / 2.0 + 15.0,
                        top + 55.0,
                    ),
                    theme.dimmed,
                    1.5,
                );
            }
            label(
                c,
                &tile.name,
                rect(left + 8.0, top + 97.0, left + tile_w - 8.0, top + 121.0),
                10.0,
                FontWeight::Medium,
                theme.ink,
            );
            let clipped = rect(
                bounds.left.max(grid.left),
                bounds.top.max(grid.top),
                bounds.right.min(grid.right),
                bounds.bottom.min(grid.bottom),
            );
            if !self.video_transferring() {
                self.settings_hit(index, clipped, action);
            }
            let status_icon = if current {
                Glyph::Check
            } else if tile.cached {
                Glyph::Play
            } else {
                Glyph::Download
            };
            let icon_bg = rect(left + 5.0, top + 5.0, left + 27.0, top + 27.0);
            c.round_rect(
                icon_bg,
                5.0,
                if current {
                    theme.accent
                } else {
                    [0.0, 0.0, 0.0, 0.5]
                },
            );
            c.glyph(status_icon, icon_bg.inset(4.0), [1.0; 4], 1.5);
            if tile.cached && !current && !self.video_transferring() {
                let delete = rect(
                    bounds.right - 27.0,
                    top + 5.0,
                    bounds.right - 5.0,
                    top + 27.0,
                );
                c.round_rect(delete, 5.0, [0.0, 0.0, 0.0, 0.55]);
                c.glyph(Glyph::Trash, delete.inset(4.0), [1.0; 4], 1.3);
                let delete = rect(
                    delete.left,
                    delete.top.max(grid.top),
                    delete.right,
                    delete.bottom.min(grid.bottom),
                );
                if delete.height() > 0.0 {
                    self.settings_hit(
                        index,
                        delete,
                        match &tile.preset_id {
                            Some(id) => SettingsAction::VideoDelete(id.clone()),
                            None => SettingsAction::VideoLocalDelete(
                                tile.local_path.clone().expect("local path"),
                            ),
                        },
                    );
                }
            }
            if let Some(task) = &self.video.task
                && tile.preset_id.is_some()
                && task.preset_id == tile.preset_id
            {
                let fraction = task
                    .total
                    .filter(|n| *n > 0)
                    .map(|n| (task.done as f64 / n as f64).clamp(0.0, 1.0) as f32)
                    .unwrap_or(0.0);
                let progress = task.total.map_or_else(
                    || video_bytes(task.done),
                    |_| format!("{:.0}%", fraction * 100.0),
                );
                c.fill_rect(
                    rect(left, top + 65.0, bounds.right, top + 95.0),
                    [0.0, 0.0, 0.0, 0.64],
                );
                label(
                    c,
                    &progress,
                    rect(left + 7.0, top + 66.0, bounds.right - 27.0, top + 90.0),
                    10.0,
                    FontWeight::Medium,
                    [1.0; 4],
                );
                c.fill_rect(
                    rect(left, top + 92.0, left + tile_w * fraction, top + 95.0),
                    theme.accent,
                );
                let cancel = rect(
                    bounds.right - 27.0,
                    top + 66.0,
                    bounds.right - 3.0,
                    top + 90.0,
                );
                c.glyph(Glyph::Close, cancel.inset(5.0), [1.0; 4], 1.5);
                let cancel = rect(
                    cancel.left,
                    cancel.top.max(grid.top),
                    cancel.right,
                    cancel.bottom.min(grid.bottom),
                );
                if cancel.height() > 0.0 {
                    self.settings_hit(index, cancel, SettingsAction::VideoCancel);
                }
            }
            c.stroke_round_rect(
                bounds.inset(0.7),
                7.0,
                if current || state.focused { 2.0 } else { 1.0 },
                if current || state.focused {
                    theme.accent
                } else {
                    theme.settings_control_border
                },
            );
        }
        c.pop_clip();
        visible.extend(nearby);
        self.queue_video_thumbnails(visible, prefetch);
        label(
            c,
            &format!("{} 个视频 · 在画库内滚动浏览", tiles.len()),
            rect(
                x + 18.0,
                grid.bottom + 8.0,
                right - 104.0,
                grid.bottom + 36.0,
            ),
            10.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_button(
            c,
            index,
            rect(
                right - 92.0,
                grid.bottom + 7.0,
                right - 60.0,
                grid.bottom + 37.0,
            ),
            SettingsButton {
                label: "",
                icon: Some(Glyph::ChevronLeft),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::VideoGridPage(false),
            self.settings_ui.video_scroll <= 0.0,
        );
        self.settings_button(
            c,
            index,
            rect(
                right - 54.0,
                grid.bottom + 7.0,
                right - 22.0,
                grid.bottom + 37.0,
            ),
            SettingsButton {
                label: "",
                icon: Some(Glyph::ChevronRight),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::VideoGridPage(true),
            self.settings_ui.video_scroll >= max_scroll,
        );
    }
}

impl App {
    fn draw_static_wallpaper_sources(
        &mut self,
        c: &mut Canvas,
        index: usize,
        y: f32,
    ) -> Result<()> {
        let theme = self.theme();
        let (x, _, right) = self.settings_origin();
        let bing_on = self.config.wallpaper.source == WallpaperSource::Bing;
        card(c, &theme, rect(x, y, right, y + BING_CARD_H));
        c.glyph(
            Glyph::Image,
            rect(x + 18.0, y + 18.0, x + 38.0, y + 38.0),
            theme.accent,
            1.7,
        );
        label(
            c,
            "Bing 每日壁纸（4K UHD）",
            rect(x + 48.0, y + 12.0, right - 88.0, y + 40.0),
            15.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.settings_toggle(
            c,
            index,
            rect(right - 64.0, y + 16.0, right - 20.0, y + 40.0),
            bing_on,
            SettingsAction::ToggleBing,
            false,
        );
        label(
            c,
            "每日自动更新",
            rect(x + 20.0, y + 48.0, x + 125.0, y + 71.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_toggle(
            c,
            index,
            rect(x + 128.0, y + 47.0, x + 172.0, y + 71.0),
            self.config.wallpaper.auto_update,
            SettingsAction::ToggleBingAuto,
            !bing_on,
        );
        self.settings_button(
            c,
            index,
            rect(right - 103.0, y + 44.0, right - 19.0, y + 74.0),
            SettingsButton {
                label: "刷新",
                icon: Some(Glyph::Refresh),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::RefreshBing,
            self.settings_ui.thumbnails_loading || self.offline,
        );
        let strip = rect(x + 18.0, y + 83.0, right - 18.0, y + 199.0);
        self.settings_ui.bing_strip = strip;
        self.settings_ui.bing_scroll = self
            .settings_ui
            .bing_scroll
            .clamp(0.0, self.bing_strip_max_scroll());
        let selected = self.store.get_state("bing_current_date")?;
        if self.bing.is_empty() {
            c.round_rect(strip, 7.0, theme.settings_control_bg);
            c.glyph(
                Glyph::Image,
                rect(
                    strip.left + 17.0,
                    strip.top + 40.0,
                    strip.left + 48.0,
                    strip.top + 71.0,
                ),
                theme.dimmed,
                1.5,
            );
            let message = if self.settings_ui.thumbnails_loading {
                "正在加载最近 7 天的壁纸…"
            } else if self.offline {
                "离线模式：暂无已缓存的 Bing 壁纸"
            } else {
                "点击刷新，浏览最近 7 天的壁纸"
            };
            wrapped(
                c,
                message,
                rect(
                    strip.left + 62.0,
                    strip.top + 43.0,
                    strip.right - 15.0,
                    strip.top + 87.0,
                ),
                12.0,
                theme.muted,
            );
        } else {
            c.push_clip(strip);
            let images = self.bing.iter().take(7).cloned().collect::<Vec<_>>();
            for (position, image) in images.iter().enumerate() {
                let left = strip.left + position as f32 * 142.0 - self.settings_ui.bing_scroll;
                let tile = rect(left, strip.top, left + 132.0, strip.bottom);
                if tile.right <= strip.left || tile.left >= strip.right {
                    continue;
                }
                let action = SettingsAction::BingImage(position);
                let current_date = image.date.to_string();
                let current = bing_on && selected.as_deref() == Some(current_date.as_str());
                let state = self.settings_state(index, &action, false);
                c.round_rect(tile, 7.0, theme.settings_control_bg);
                if !c.draw_thumbnail(&current_date, tile, 7.0) {
                    c.round_rect(tile, 7.0, theme.hover_fill);
                    c.glyph(
                        Glyph::Image,
                        rect(left + 53.0, strip.top + 34.0, left + 79.0, strip.top + 60.0),
                        theme.dimmed,
                        1.5,
                    );
                }
                // Dates remain readable without obscuring the picture; hover adds its title.
                let overlay_top = if state.hovered || state.focused {
                    strip.top + 53.0
                } else {
                    strip.top + 88.0
                };
                c.push_clip(tile);
                c.fill_rect(
                    rect(left, overlay_top, left + 132.0, strip.bottom),
                    [0.0, 0.0, 0.0, 0.52],
                );
                label(
                    c,
                    &image.date.format("%m 月 %d 日").to_string(),
                    rect(
                        left + 9.0,
                        overlay_top + 3.0,
                        left + 122.0,
                        overlay_top + 26.0,
                    ),
                    11.0,
                    FontWeight::Medium,
                    hex("#FFFFFF"),
                );
                if state.hovered || state.focused {
                    wrapped(
                        c,
                        &image.title,
                        rect(
                            left + 9.0,
                            overlay_top + 28.0,
                            left + 123.0,
                            strip.bottom - 4.0,
                        ),
                        10.0,
                        hex("#FFFFFF"),
                    );
                }
                c.pop_clip();
                if current {
                    c.fill_circle(left + 114.0, strip.top + 16.0, 9.0, theme.accent);
                    c.glyph(
                        Glyph::Check,
                        rect(
                            left + 108.0,
                            strip.top + 10.0,
                            left + 120.0,
                            strip.top + 22.0,
                        ),
                        theme.settings_primary_text,
                        1.6,
                    );
                }
                c.stroke_round_rect(
                    tile.inset(0.8),
                    7.0,
                    if current || state.focused { 2.0 } else { 1.0 },
                    if current || state.focused {
                        theme.accent
                    } else {
                        theme.settings_control_border
                    },
                );
                self.settings_hit(
                    index,
                    rect(
                        tile.left.max(strip.left),
                        tile.top,
                        tile.right.min(strip.right),
                        tile.bottom,
                    ),
                    action,
                );
            }
            c.pop_clip();
        }
        let selected_image = selected
            .as_ref()
            .and_then(|date| {
                self.bing
                    .iter()
                    .find(|image| image.date.to_string() == *date)
            })
            .or_else(|| self.bing.first());
        let copyright = selected_image
            .map(|image| image.copyright.clone())
            .unwrap_or_else(|| "图片来自 Bing；已下载的壁纸可离线使用".to_owned());
        label(
            c,
            &copyright,
            rect(x + 20.0, y + 205.0, right - 99.0, y + 230.0),
            10.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_button(
            c,
            index,
            rect(right - 84.0, y + 202.0, right - 54.0, y + 231.0),
            SettingsButton {
                label: "",
                icon: Some(Glyph::ChevronLeft),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::BingPrevious,
            self.settings_ui.bing_scroll <= 0.0,
        );
        self.settings_button(
            c,
            index,
            rect(right - 50.0, y + 202.0, right - 20.0, y + 231.0),
            SettingsButton {
                label: "",
                icon: Some(Glyph::ChevronRight),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::BingNext,
            self.settings_ui.bing_scroll >= self.bing_strip_max_scroll(),
        );

        let source_y = y + BING_CARD_H + CARD_GAP;
        card(
            c,
            &theme,
            rect(x, source_y, right, source_y + SOURCE_CARD_H),
        );
        self.settings_button(
            c,
            index,
            rect(x + 18.0, source_y + 15.0, x + 174.0, source_y + 49.0),
            SettingsButton {
                label: "选择本地图片",
                icon: Some(Glyph::ImagePlus),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::LocalWallpaper,
            false,
        );
        self.settings_button(
            c,
            index,
            rect(x + 186.0, source_y + 15.0, x + 333.0, source_y + 49.0),
            SettingsButton {
                label: "使用系统壁纸",
                icon: Some(Glyph::Image),
                kind: if self.config.wallpaper.source == WallpaperSource::System {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                },
            },
            SettingsAction::SystemWallpaper,
            false,
        );
        let current = match self.config.wallpaper.source {
            WallpaperSource::System => "当前使用 Windows 系统壁纸".to_owned(),
            WallpaperSource::Bing => "当前使用 Bing 每日壁纸".to_owned(),
            WallpaperSource::Video => "当前使用动态视频壁纸".to_owned(),
            WallpaperSource::Local => self
                .config
                .wallpaper
                .local_image
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| format!("当前图片：{}", name.to_string_lossy()))
                .unwrap_or_else(|| "尚未选择本地图片".to_owned()),
        };
        label(
            c,
            &current,
            rect(x + 19.0, source_y + 53.0, right - 18.0, source_y + 75.0),
            10.0,
            FontWeight::Regular,
            theme.muted,
        );

        Ok(())
    }
    fn scale_dropdown_rect(&self) -> R {
        self.settings_ui.scale_dropdown_rect
    }

    pub(super) fn draw_scale_dropdown(&mut self, c: &mut Canvas, index: usize, _width: f32) {
        let theme = self.theme();
        let button = self.scale_dropdown_rect();
        let viewport = self.settings_ui.viewport;
        if button.bottom <= viewport.top || button.top >= viewport.bottom {
            self.settings_ui.scale_open = false;
            return;
        }
        let top = if button.bottom + 130.0 <= viewport.bottom {
            button.bottom + 4.0
        } else {
            (button.top - 130.0).max(viewport.top + 4.0)
        };
        let r = rect(button.left, top, button.right, top + 126.0);
        self.panes[index].hits.retain(|hit| {
            hit.rect.right <= r.left
                || hit.rect.left >= r.right
                || hit.rect.bottom <= r.top
                || hit.rect.top >= r.bottom
        });
        c.round_rect(
            rect(r.left - 2.0, r.top + 3.0, r.right + 2.0, r.bottom + 4.0),
            8.0,
            alpha(theme.ink, 0.09),
        );
        c.round_rect(r, 8.0, theme.settings_control_bg);
        c.stroke_round_rect(r, 8.0, 1.0, theme.settings_control_border);
        let active = match self.config.wallpaper.scale_mode {
            ScaleMode::Fill => 0,
            ScaleMode::Fit => 1,
            ScaleMode::Center => 2,
        };
        for (option, name) in ["填充", "适应", "居中"].iter().enumerate() {
            let row = rect(
                r.left + 4.0,
                r.top + 4.0 + option as f32 * 39.0,
                r.right - 4.0,
                r.top + 43.0 + option as f32 * 39.0,
            );
            let action = SettingsAction::Scale(option as u32);
            let state = self.settings_state(index, &action, false);
            if state.hovered || state.focused {
                c.round_rect(row, 5.0, theme.settings_control_hover);
            }
            label(
                c,
                name,
                rect(row.left + 12.0, row.top, row.right - 33.0, row.bottom),
                13.0,
                FontWeight::Regular,
                theme.ink,
            );
            if active == option {
                c.glyph(
                    Glyph::Check,
                    rect(
                        row.right - 25.0,
                        row.top + 12.0,
                        row.right - 10.0,
                        row.bottom - 12.0,
                    ),
                    theme.accent,
                    1.8,
                );
            }
            self.settings_hit(index, row, action);
        }
    }

    pub(super) fn bing_strip_max_scroll(&self) -> f32 {
        let content_width = self.bing.len().min(7) as f32 * 142.0 - 10.0;
        (content_width - self.settings_ui.bing_strip.width()).max(0.0)
    }

    pub(super) fn wallpaper_settings_action(&mut self, action: &SettingsAction) -> Result<bool> {
        match action {
            SettingsAction::WallpaperTab(dynamic) => {
                self.settings_ui.wallpaper_video = Some(*dynamic);
                self.settings_ui.scroll[0] = 0.0;
                self.settings_ui.scale_open = false;
                self.settings_ui.video_clear_confirm = false;
                self.refresh_video_cache();
                if *dynamic {
                    self.reset_video_thumbnails();
                } else {
                    self.start_thumbnails();
                }
            }
            SettingsAction::VideoFilter(filter) => {
                self.settings_ui.video_filter = *filter;
                self.settings_ui.video_scroll = 0.0;
                self.settings_ui.video_clear_confirm = false;
                self.video.thumbnail_failed.clear();
                self.video.thumbnail_error_logged = false;
            }
            SettingsAction::VideoPreset(id) => self.start_preset_video(id)?,
            SettingsAction::VideoDelete(id) => self.delete_video_cache(id)?,
            SettingsAction::VideoLocalSelect(path) => self.select_video(path.clone(), None)?,
            SettingsAction::VideoLocalDelete(path) => self.delete_local_video_cache(path)?,
            SettingsAction::VideoLocal => {
                if let Some(hwnd) = self.window(SETTINGS) {
                    self.settings_ui.modal_guard = true;
                    let selected = pick_video_file(hwnd);
                    self.settings_ui.modal_guard = false;
                    if let Some(path) = selected {
                        self.start_local_video(path)?;
                    }
                }
            }
            SettingsAction::VideoPause => self.toggle_video_paused()?,
            SettingsAction::VideoAutoPause => {
                self.config.wallpaper.video_auto_pause = !self.config.wallpaper.video_auto_pause;
                self.config.save(&self.paths)?;
                self.refresh_video_pause();
            }
            SettingsAction::VideoQuality(mode) => {
                if self.config.wallpaper.video_quality != *mode {
                    self.config.wallpaper.video_quality = *mode;
                    self.config.save(&self.paths)?;
                    if self.config.wallpaper.source == WallpaperSource::Video {
                        self.stop_video_playback();
                        self.refresh_backdrop()?;
                    }
                    self.invalidate();
                }
            }
            SettingsAction::VideoCancel => self.cancel_video_task(),
            SettingsAction::VideoRuntime => self.start_ffmpeg_download()?,
            SettingsAction::VideoClear => self.settings_ui.video_clear_confirm = true,
            SettingsAction::VideoClearConfirm => {
                self.clear_unused_videos()?;
                self.settings_ui.video_clear_confirm = false;
            }
            SettingsAction::VideoGridPage(next) => {
                let step = if *next { 268.0 } else { -268.0 };
                self.settings_ui.video_scroll = (self.settings_ui.video_scroll + step)
                    .clamp(0.0, self.settings_ui.video_grid_max_scroll);
            }
            SettingsAction::ToggleBing => {
                self.wallpaper_request = self.wallpaper_request.wrapping_add(1);
                if self.config.wallpaper.source == WallpaperSource::Bing {
                    self.config.wallpaper.source = if self
                        .config
                        .wallpaper
                        .local_image
                        .as_ref()
                        .is_some_and(|path| path.is_file())
                    {
                        WallpaperSource::Local
                    } else {
                        WallpaperSource::System
                    };
                    self.config.save(&self.paths)?;
                    self.refresh_backdrop()?;
                } else {
                    self.config.wallpaper.source = WallpaperSource::Bing;
                    self.config.save(&self.paths)?;
                    self.refresh_backdrop()?;
                    self.start_sync(false);
                    self.start_thumbnails();
                }
            }
            SettingsAction::ToggleBingAuto => {
                if self.config.wallpaper.source == WallpaperSource::Bing {
                    self.config.wallpaper.auto_update = !self.config.wallpaper.auto_update;
                    self.config.save(&self.paths)?;
                }
            }
            SettingsAction::RefreshBing => {
                self.start_thumbnails();
                self.start_sync(true);
            }
            SettingsAction::BingImage(position) => {
                if let Some(image) = self.bing.get(*position).cloned() {
                    self.download_history(image);
                }
            }
            SettingsAction::BingPrevious => {
                self.settings_ui.bing_scroll = (self.settings_ui.bing_scroll - 284.0).max(0.0)
            }
            SettingsAction::BingNext => {
                self.settings_ui.bing_scroll =
                    (self.settings_ui.bing_scroll + 284.0).min(self.bing_strip_max_scroll())
            }
            SettingsAction::LocalWallpaper => {
                if let Some(hwnd) = self.window(SETTINGS) {
                    self.settings_ui.modal_guard = true;
                    let selected = pick_file(hwnd, false);
                    self.settings_ui.modal_guard = false;
                    if let Some(path) = selected {
                        let imported = SyncService::import_local(&self.paths, &path)?;
                        self.wallpaper_request = self.wallpaper_request.wrapping_add(1);
                        self.config.wallpaper.source = WallpaperSource::Local;
                        self.apply_wallpaper(imported)?;
                        self.status = "已应用本地壁纸".to_owned();
                    }
                }
            }
            SettingsAction::SystemWallpaper => {
                self.wallpaper_request = self.wallpaper_request.wrapping_add(1);
                self.config.wallpaper.source = WallpaperSource::System;
                self.config.save(&self.paths)?;
                self.refresh_backdrop()?;
                self.status = "正在使用 Windows 系统壁纸".to_owned();
            }
            SettingsAction::ScaleDropdown => {
                self.settings_ui.scale_open = !self.settings_ui.scale_open
            }
            SettingsAction::Scale(option) => {
                self.config.wallpaper.scale_mode = match option {
                    1 => ScaleMode::Fit,
                    2 => ScaleMode::Center,
                    _ => ScaleMode::Fill,
                };
                self.settings_ui.scale_open = false;
                self.config.save(&self.paths)?;
                self.refresh_backdrop()?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_height_covers_static_and_responsive_dynamic_layouts() {
        for width in [400.0, 629.0, 630.0, 840.0] {
            for dynamic in [false, true] {
                for runtime_banner in [false, true] {
                    for transfer in [false, true] {
                        let layout =
                            WallpaperSettingsLayout::new(width, dynamic, runtime_banner, transfer);
                        let expected = if dynamic {
                            (if width < WIDE_CONTENT_WIDTH {
                                1091.0
                            } else {
                                1027.0
                            }) + if runtime_banner { 112.0 } else { 0.0 }
                                + if transfer { 56.0 } else { 0.0 }
                        } else {
                            666.0
                        };
                        assert_eq!(layout.height, expected);
                        assert_eq!(
                            layout.height - WALLPAPER_BOTTOM_PADDING,
                            layout.effects_top + SCALE_CARD_H + (EFFECT_CARD_H + CARD_GAP) * 2.0,
                        );
                        for viewport_height in [280.0, 424.0, 652.0] {
                            let maximum = (layout.height - viewport_height).max(0.0);
                            let bottom =
                                CONTENT_TOP - maximum + layout.height - WALLPAPER_BOTTOM_PADDING;
                            assert!(bottom <= CONTENT_TOP + viewport_height);
                            assert_eq!(
                                CONTENT_TOP + viewport_height - bottom,
                                WALLPAPER_BOTTOM_PADDING,
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn four_video_modes_fit_responsive_switch_and_description_rows() {
        assert_eq!(
            VIDEO_QUALITY_MODES,
            [
                VideoQualityMode::EcoQuality,
                VideoQualityMode::EcoSmooth,
                VideoQualityMode::Balanced,
                VideoQualityMode::High,
            ],
        );
        assert_eq!(
            VIDEO_QUALITY_LABELS,
            ["节能画质", "节能流畅", "均衡", "原画"]
        );
        assert_eq!(VIDEO_QUALITY_MODES.len(), VIDEO_QUALITY_LABELS.len());
        for width in [400.0, 629.0, 630.0, 840.0] {
            let sources = VideoSourcesLayout::new(width, false, false);
            let quality = VideoQualityLayout::new(0.0, 0.0, width, sources.stacked_quality);
            assert_eq!(
                sources.quality_height,
                if width < WIDE_CONTENT_WIDTH {
                    94.0
                } else {
                    66.0
                }
            );
            assert_eq!(quality.switch.height(), 32.0);
            assert_eq!(quality.description.height(), 22.0);
            assert!(quality.description.bottom < sources.quality_height);
            // The switch has a 3 px outer inset and a 3 px inset per label.
            let label_width = (quality.switch.width() - 6.0) / 4.0 - 6.0;
            let label_height = quality.switch.height() - 12.0;
            for text in VIDEO_QUALITY_LABELS {
                assert!(label_width >= text.chars().count() as f32 * 12.0);
                assert!(label_height >= 12.0);
            }
            for mode in VIDEO_QUALITY_MODES {
                let description = video_quality_description(mode, sources.stacked_quality);
                // Generous glyph-width budget for the 11 px, single-line description.
                let width_budget: f32 = description
                    .chars()
                    .map(|ch| if ch.is_ascii() { 9.0 } else { 11.0 })
                    .sum();
                assert!(width_budget <= quality.description.width(), "{description}");
                if matches!(
                    mode,
                    VideoQualityMode::EcoQuality | VideoQualityMode::EcoSmooth
                ) {
                    assert!(description.contains("保留原"));
                    assert!(description.contains("目标 GPU ≤5%"));
                    assert!(description.contains(match mode {
                        VideoQualityMode::EcoQuality => "1080P · 10Hz",
                        VideoQualityMode::EcoSmooth => "720P · 20Hz",
                        _ => unreachable!(),
                    }));
                }
            }
        }
    }

    #[test]
    fn video_layout_keeps_controls_progress_and_gallery_footer_inside_cards() {
        for width in [400.0, 629.0, 630.0, 840.0] {
            for runtime_banner in [false, true] {
                for transfer in [false, true] {
                    let layout = VideoSourcesLayout::new(width, runtime_banner, transfer);
                    let quality_top = VIDEO_STATUS_EXTRA_H + 140.0;
                    let quality =
                        VideoQualityLayout::new(0.0, quality_top, width, layout.stacked_quality);
                    let cache_top = VIDEO_STATUS_EXTRA_H + layout.quality_height + 140.0;
                    let cache_bottom = cache_top + 32.0;
                    assert!(quality_top > VIDEO_STATUS_EXTRA_H + 135.0);
                    assert!(quality.description.top > quality.switch.bottom);
                    assert!(quality.description.bottom < cache_top);
                    assert!(quality.description.left >= 18.0);
                    assert!(quality.description.right <= width - 18.0);
                    assert!(cache_bottom <= layout.controls_height - 8.0);
                    if transfer {
                        let progress_top = VIDEO_STATUS_EXTRA_H + layout.quality_height + 177.0;
                        let progress_bottom = VIDEO_STATUS_EXTRA_H + layout.quality_height + 220.0;
                        assert!(progress_top > cache_bottom);
                        assert!(progress_bottom <= layout.controls_height - 16.0);
                    }
                    assert_eq!(
                        layout.gallery_top,
                        layout.controls_top + layout.controls_height + CARD_GAP,
                    );
                    assert_eq!(
                        layout.controls_top,
                        if runtime_banner {
                            VIDEO_RUNTIME_CARD_H + CARD_GAP
                        } else {
                            0.0
                        },
                    );
                    let grid_bottom = layout.gallery.grid_top + VIDEO_GRID_H;
                    assert!(grid_bottom + 37.0 < layout.gallery.height);
                    assert_eq!(
                        layout.height,
                        layout.gallery_top + layout.gallery.height + CARD_GAP
                    );
                    assert_eq!(
                        layout.gallery.filter_columns,
                        if width < WIDE_CONTENT_WIDTH { 4 } else { 7 }
                    );
                }
            }
        }
    }
}
