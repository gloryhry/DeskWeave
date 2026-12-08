use super::*;

impl App {
    /// Keep system wallpaper under Explorer's ownership while sampling it for card material.
    pub(super) fn refresh_backdrop(&mut self) -> Result<()> {
        let path = match self.config.wallpaper.source {
            WallpaperSource::System => host::current_system_wallpaper(),
            WallpaperSource::Local => self.config.wallpaper.local_image.clone(),
            WallpaperSource::Bing => self
                .store
                .get_state("bing_current_path")?
                .map(PathBuf::from),
        };
        if self.config.wallpaper.source != WallpaperSource::System && self.window(BG).is_none() {
            let mr = self.monitor.monitor_rect;
            let hwnd = self.new_pane(BG, "DeskWeave 壁纸", mr, false)?;
            if let Some(host) = &mut self.host {
                self.attachments.push(hr(host.attach_background(hwnd, mr))?);
            }
            unsafe {
                if self.preview {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_BOTTOM),
                        mr.left,
                        mr.top,
                        mr.width(),
                        mr.height(),
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    )?;
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
        if self.config.wallpaper.source == WallpaperSource::System && !self.preview {
            if let Some(hwnd) = self.window(BG) {
                if let Some(index) = self.pane_index(hwnd) {
                    self.panes.remove(index);
                }
                self.attachments.retain(|a| a.window != hwnd);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            self.wallpaper = None;
        }
        if self.decode_running {
            self.decode_again = true;
            self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
            self.invalidate();
            return Ok(());
        }
        let Some(path) = path.filter(|p| p.is_file()) else {
            if self.config.wallpaper.source == WallpaperSource::System {
                self.preview_background = false;
                if let Some(canvas) = self.panes.iter_mut().find_map(|pane| pane.canvas.as_mut()) {
                    canvas.clear_shared_backdrop();
                }
            } else {
                self.status = "尚未找到所选壁纸，保留当前画面；请选择图片或更新 Bing".into();
            }
            self.invalidate();
            return Ok(());
        };
        self.decode_wallpaper(path);
        Ok(())
    }

    pub(super) fn decode_wallpaper(&mut self, path: PathBuf) {
        if self.decode_running {
            self.decode_again = true;
            return;
        }
        self.decode_running = true;
        self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
        let generation = self.wallpaper_generation;
        let source = self.config.wallpaper.source;
        let width = self.monitor.monitor_rect.width() as u32;
        let height = self.monitor.monitor_rect.height() as u32;
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = prepare_background(&path, width, height);
            let _ = sender.send(match result {
                Ok(image) => WorkResult::Prepared(generation, source, path, image),
                Err(error) => WorkResult::DecodeFailed(
                    generation,
                    source,
                    format!("壁纸解码失败，保留当前画面：{error}"),
                ),
            });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }

    pub(super) fn apply_wallpaper(&mut self, path: PathBuf) -> Result<()> {
        match self.config.wallpaper.source {
            WallpaperSource::Local => self.config.wallpaper.local_image = Some(path.clone()),
            WallpaperSource::Bing => self
                .store
                .set_state("bing_current_path", &path.to_string_lossy())?,
            WallpaperSource::System => {}
        }
        self.wallpaper = Some(path);
        self.config.save(&self.paths)?;
        self.refresh_backdrop()
    }

    pub(super) fn accept_prepared(
        &mut self,
        generation: u64,
        source: WallpaperSource,
        path: PathBuf,
        image: PreparedImage,
    ) -> Result<()> {
        self.decode_running = false;
        let upload_result = (|| -> Result<()> {
            if generation == self.wallpaper_generation && source == self.config.wallpaper.source {
                let monitor_dips = (
                    self.monitor.monitor_rect.width() as f32 / self.dpi,
                    self.monitor.monitor_rect.height() as f32 / self.dpi,
                );
                let mode = format!("{:?}", self.config.wallpaper.scale_mode).to_lowercase();
                // Upload the single low-resolution material texture shared by all panes first.
                if let Some(canvas) = self.panes.iter_mut().find_map(|pane| pane.canvas.as_mut()) {
                    canvas.set_shared_backdrop(
                        &image,
                        monitor_dips,
                        &mode,
                        self.config.wallpaper.dim,
                    )?;
                }
                if let Some(index) = self.window(BG).and_then(|hwnd| self.pane_index(hwnd))
                    && let Some(canvas) = self.panes[index].canvas.as_mut()
                {
                    canvas.set_prepared_background(image)?;
                    self.preview_background = true;
                }
                if source != WallpaperSource::System {
                    self.wallpaper = Some(path);
                }
            }
            Ok(())
        })();
        let deferred_result = if std::mem::take(&mut self.decode_again) {
            self.refresh_backdrop()
        } else {
            Ok(())
        };
        self.invalidate();
        upload_result.and(deferred_result)
    }

    pub(super) fn start_thumbnails(&mut self) {
        if self.settings_ui.thumbnails_loading {
            return;
        }
        self.settings_ui.thumbnails_loading = true;
        let cached = self.bing.clone();
        let paths = self.paths.clone();
        let market = self.config.wallpaper.market.clone();
        let offline = self.offline || self.preview;
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let mut history = cached;
            let api = SyncService::new().ok();
            if !offline
                && let Some(api) = &api
                && let Ok(latest) = api.refresh_bing_history(&paths, &market, false)
            {
                history = latest;
            }
            let mut thumbnails = Vec::new();
            for entry in history.iter().take(7) {
                let path = if offline {
                    Some(bing_thumbnail_cache_path(&paths, entry.date)).filter(|p| p.is_file())
                } else {
                    api.as_ref()
                        .and_then(|api| api.download_bing_thumbnail(&paths, entry).ok())
                };
                if let Some(path) = path
                    && let Ok(image) = prepare_background(&path, 400, 240)
                {
                    thumbnails.push((entry.date.to_string(), image));
                }
            }
            let _ = sender.send(WorkResult::Thumbnails(history, thumbnails));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }

    pub(super) fn download_history(&mut self, image: BingImage) {
        self.config.wallpaper.source = WallpaperSource::Bing;
        if let Err(error) = self.config.save(&self.paths) {
            self.fault(error);
            return;
        }
        self.status = format!("正在下载 {} 的壁纸…", image.date);
        let generation = self.wallpaper_request.wrapping_add(1);
        self.wallpaper_request = generation;
        let paths = self.paths.clone();
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result =
                (|| -> Result<PathBuf> { SyncService::new()?.download_bing(&paths, &image) })();
            let _ = sender.send(match result {
                Ok(path) => WorkResult::HistoryWallpaper(generation, image.date, path),
                Err(error) => WorkResult::Failed(format!("下载失败，保留当前壁纸：{error:#}")),
            });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }
}
