use super::*;

impl App {
    pub(super) fn draw_general_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        _width: f32,
    ) -> Result<f32> {
        let theme = self.theme();
        let (x, y, right) = self.settings_origin();
        card(c, &theme, rect(x, y, right, y + 112.0));
        label(
            c,
            "启动与运行",
            rect(x + 22.0, y + 15.0, right - 22.0, y + 43.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "开机自动启动",
            rect(x + 22.0, y + 55.0, right - 90.0, y + 81.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        label(
            c,
            if self.no_autostart {
                "预览运行时不修改系统启动项"
            } else {
                "登录 Windows 后自动整理桌面"
            },
            rect(x + 22.0, y + 80.0, right - 90.0, y + 101.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_toggle(
            c,
            index,
            rect(right - 66.0, y + 66.0, right - 22.0, y + 90.0),
            self.config.auto_start,
            SettingsAction::ToggleAutostart,
            self.no_autostart,
        );
        let backup_y = y + 128.0;
        let confirmation = self.settings_ui.restore_path.is_some();
        let backup_height = if confirmation { 270.0 } else { 180.0 };
        card(
            c,
            &theme,
            rect(x, backup_y, right, backup_y + backup_height),
        );
        label(
            c,
            "数据备份",
            rect(x + 22.0, backup_y + 15.0, right - 22.0, backup_y + 44.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        wrapped(
            c,
            "备份分区、日历备忘、待办、颜色和设置。导入前会自动保存当前数据。",
            rect(x + 22.0, backup_y + 52.0, right - 22.0, backup_y + 91.0),
            12.0,
            theme.muted,
        );
        self.settings_button(
            c,
            index,
            rect(x + 22.0, backup_y + 105.0, x + 163.0, backup_y + 141.0),
            SettingsButton {
                label: "导出备份",
                icon: Some(Glyph::Folder),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::ExportBackup,
            false,
        );
        self.settings_button(
            c,
            index,
            rect(x + 177.0, backup_y + 105.0, x + 318.0, backup_y + 141.0),
            SettingsButton {
                label: "导入备份",
                icon: Some(Glyph::Refresh),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::ImportBackup,
            false,
        );
        label(
            c,
            "备份保存在你选择的文件夹中",
            rect(x + 23.0, backup_y + 148.0, right - 22.0, backup_y + 170.0),
            11.0,
            FontWeight::Regular,
            theme.dimmed,
        );
        if let Some(path) = self.settings_ui.restore_path.as_ref() {
            let name = path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            divider(c, &theme, x + 22.0, backup_y + 180.0, right - 22.0);
            label(
                c,
                &format!("将恢复：{name}"),
                rect(x + 22.0, backup_y + 186.0, right - 22.0, backup_y + 211.0),
                12.0,
                FontWeight::Medium,
                theme.ink,
            );
            label(
                c,
                "恢复后会替换当前数据",
                rect(x + 22.0, backup_y + 220.0, right - 222.0, backup_y + 253.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            self.settings_button(
                c,
                index,
                rect(
                    right - 205.0,
                    backup_y + 220.0,
                    right - 125.0,
                    backup_y + 255.0,
                ),
                SettingsButton {
                    label: "取消",
                    icon: None,
                    kind: ButtonKind::Secondary,
                },
                SettingsAction::CancelRestore,
                false,
            );
            self.settings_button(
                c,
                index,
                rect(
                    right - 114.0,
                    backup_y + 220.0,
                    right - 22.0,
                    backup_y + 255.0,
                ),
                SettingsButton {
                    label: "恢复备份",
                    icon: None,
                    kind: ButtonKind::Primary,
                },
                SettingsAction::RestoreBackup,
                false,
            );
        }
        let storage_y = backup_y + backup_height + 16.0;
        card(c, &theme, rect(x, storage_y, right, storage_y + 132.0));
        label(
            c,
            "本地存储",
            rect(x + 22.0, storage_y + 16.0, right - 22.0, storage_y + 44.0),
            15.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            &self.display_demo_path(&self.paths.root.to_string_lossy()),
            rect(x + 22.0, storage_y + 47.0, right - 22.0, storage_y + 73.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_button(
            c,
            index,
            rect(x + 22.0, storage_y + 83.0, x + 179.0, storage_y + 115.0),
            SettingsButton {
                label: "打开数据文件夹",
                icon: Some(Glyph::Folder),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::OpenDataFolder,
            false,
        );
        let about_y = storage_y + 148.0;
        label(
            c,
            &format!("DeskWeave {}", env!("CARGO_PKG_VERSION")),
            rect(x + 2.0, about_y, right - 5.0, about_y + 26.0),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        label(
            c,
            "Windows 原生桌面分区与日历",
            rect(x + 2.0, about_y + 28.0, right - 5.0, about_y + 49.0),
            11.0,
            FontWeight::Regular,
            theme.dimmed,
        );
        Ok(backup_height + 340.0)
    }

    pub(super) fn general_settings_action(&mut self, action: &SettingsAction) -> Result<bool> {
        match action {
            SettingsAction::ToggleAutostart => {
                if !self.no_autostart {
                    let enabled = !self.config.auto_start;
                    hr(host::set_autostart(enabled))?;
                    self.config.auto_start = enabled;
                    self.config.save(&self.paths)?;
                    self.status = if enabled {
                        "已开启开机自启"
                    } else {
                        "已关闭开机自启"
                    }
                    .to_owned();
                }
            }
            SettingsAction::ExportBackup => {
                self.save_memo()?;
                self.save_settings_edits()?;
                if let Some(hwnd) = self.window(SETTINGS) {
                    self.settings_ui.modal_guard = true;
                    let folder = pick_file(hwnd, true);
                    self.settings_ui.modal_guard = false;
                    if let Some(folder) = folder {
                        let destination = unique_backup_directory(&folder);
                        let backup_paths = AppPaths::at(&destination);
                        self.config.save(&backup_paths)?;
                        self.store.backup_to(&backup_paths.database)?;
                        self.status = format!("已导出数据与配置：{}", destination.display());
                    }
                }
            }
            SettingsAction::ImportBackup => {
                if let Some(hwnd) = self.window(SETTINGS) {
                    self.settings_ui.modal_guard = true;
                    let source = pick_file(hwnd, false);
                    self.settings_ui.modal_guard = false;
                    if let Some(source) = source {
                        if source == self.paths.database {
                            self.status = "请选择导出的备份文件".to_owned();
                            return Ok(true);
                        }
                        self.settings_ui.restore_path = Some(source);
                    }
                }
            }
            SettingsAction::RestoreBackup => {
                let Some(source) = self.settings_ui.restore_path.clone() else {
                    return Ok(true);
                };
                // Validate a paired config before changing the active database.
                let restored_config = read_backup_config(&source)?;
                self.save_memo()?;
                self.save_settings_edits()?;
                let backup = unique_backup_directory(&self.paths.root.join("backups"));
                let backup_paths = AppPaths::at(&backup);
                self.config.save(&backup_paths)?;
                self.store.backup_to(&backup_paths.database)?;
                self.store.restore_from(&source)?;
                if let Some(config) = restored_config {
                    config.save(&self.paths)?;
                    if !self.no_autostart && config.auto_start != self.config.auto_start {
                        hr(host::set_autostart(config.auto_start))?;
                    }
                    self.config = config;
                    self.refresh_theme();
                }
                self.split_baseline = None;
                self.settings_ui.restore_path = None;
                self.settings_ui.rename = None;
                self.settings_ui.delete_confirm = None;
                self.selected.clear();
                self.partition_ui.clear();
                self.settings_ui.scroll.fill(0.0);
                self.folder_cache.clear();
                self.resolved_refs.clear();
                self.countdown_ui.events = self.store.countdown_events()?;
                self.close_countdown_editor();
                for partition in self.store.partitions()? {
                    self.populate_folder_cache_for(&partition);
                }
                self.refresh_files()?;
                self.sync_partition_panes()?;
                self.sync_chrome_layout()?;
                self.queue_refresh();
                if let (Some(hwnd), Some(date)) = (self.window(MEMO), self.memo_date) {
                    let day = self.store.day(date)?;
                    self.build_memo(hwnd, &day)?;
                }
                self.refresh_backdrop()?;
                self.build_settings()?;
                self.status = format!("备份已恢复；恢复前的数据保存在 {}", backup.display());
            }
            SettingsAction::CancelRestore => self.settings_ui.restore_path = None,
            SettingsAction::OpenDataFolder => {
                let item = hr(host::shell_item_from_path(&self.paths.root))?;
                hr(host::shell_open(&item))?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn unique_backup_directory(folder: &std::path::Path) -> PathBuf {
    let timestamp = Local::now().format("%Y%m%d-%H%M%S");
    let stem = format!("deskweave-backup-{timestamp}");
    let mut destination = folder.join(&stem);
    let mut sequence = 2;
    while destination.exists() {
        destination = folder.join(format!("{stem}-{sequence}"));
        sequence += 1;
    }
    destination
}

fn read_backup_config(source: &std::path::Path) -> Result<Option<AppConfig>> {
    let paired = source.with_extension("config.toml");
    let sibling = source.parent().unwrap_or_else(|| std::path::Path::new("."));
    let config = if paired.is_file() {
        paired
    } else if matches!(
        source.file_name().and_then(|name| name.to_str()),
        Some("deskweave.db" | "bizhi.db")
    ) && sibling.join("config.toml").is_file()
    {
        sibling.join("config.toml")
    } else {
        return Ok(None);
    };
    let mut paths = AppPaths::at(sibling);
    paths.config = config;
    AppConfig::load(&paths)
        .context("备份配置无效，当前数据尚未替换")
        .map(Some)
}
