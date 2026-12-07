use super::*;

const BING_CARD_H: f32 = 236.0;
const SOURCE_CARD_H: f32 = 122.0;
const EFFECT_CARD_H: f32 = 82.0;
const CARD_GAP: f32 = 12.0;

impl App {
    pub(super) fn draw_wallpaper_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        _width: f32,
    ) -> Result<f32> {
        let theme = self.theme();
        let (x, y, right) = self.settings_origin();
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
        label(
            c,
            "缩放方式",
            rect(x + 20.0, source_y + 81.0, right - 200.0, source_y + 109.0),
            12.0,
            FontWeight::Medium,
            theme.ink,
        );
        let dropdown = self.scale_dropdown_rect();
        let scale_label = match self.config.wallpaper.scale_mode {
            ScaleMode::Fill => "填充",
            ScaleMode::Fit => "适应",
            ScaleMode::Center => "居中",
        };
        widgets::draw_dropdown(
            c,
            &theme,
            dropdown,
            scale_label,
            self.settings_state(index, &SettingsAction::ScaleDropdown, false),
        );
        self.settings_hit(index, dropdown, SettingsAction::ScaleDropdown);

        let dim_y = source_y + SOURCE_CARD_H + CARD_GAP;
        card(c, &theme, rect(x, dim_y, right, dim_y + EFFECT_CARD_H));
        label(
            c,
            "背景暗化",
            rect(x + 20.0, dim_y + 12.0, right - 90.0, dim_y + 37.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        label(
            c,
            &format!("{}%", (self.config.wallpaper.dim * 100.0).round() as i32),
            rect(right - 78.0, dim_y + 12.0, right - 20.0, dim_y + 37.0),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        self.settings_slider(
            c,
            index,
            rect(x + 20.0, dim_y + 49.0, right - 20.0, dim_y + 69.0),
            self.config.wallpaper.dim,
            SettingsSlider::Dim,
        );
        let blur_y = dim_y + EFFECT_CARD_H + CARD_GAP;
        card(c, &theme, rect(x, blur_y, right, blur_y + EFFECT_CARD_H));
        label(
            c,
            "背景模糊",
            rect(x + 20.0, blur_y + 12.0, right - 90.0, blur_y + 37.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        label(
            c,
            &format!("{:.0}", self.config.wallpaper.blur),
            rect(right - 78.0, blur_y + 12.0, right - 20.0, blur_y + 37.0),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        self.settings_slider(
            c,
            index,
            rect(x + 20.0, blur_y + 49.0, right - 20.0, blur_y + 69.0),
            self.config.wallpaper.blur / 32.0,
            SettingsSlider::Blur,
        );
        Ok(BING_CARD_H + SOURCE_CARD_H + EFFECT_CARD_H * 2.0 + CARD_GAP * 3.0 + 12.0)
    }

    fn scale_dropdown_rect(&self) -> R {
        let (_, y, right) = self.settings_origin();
        let top = y + BING_CARD_H + CARD_GAP + 79.0;
        rect(right - 188.0, top, right - 18.0, top + 32.0)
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
