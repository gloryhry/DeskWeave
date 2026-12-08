use super::*;

const PARTITION_HEADER: f32 = 64.0;
const PARTITION_ROW: f32 = 90.0;

impl App {
    pub(super) fn draw_partition_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        _width: f32,
    ) -> Result<f32> {
        let theme = self.theme();
        let (x, y, right) = self.settings_origin();
        let partitions = self.store.partitions()?;
        let extra = if self.settings_ui.delete_confirm.is_some() {
            64.0
        } else {
            0.0
        };
        let list_height = PARTITION_HEADER + partitions.len() as f32 * PARTITION_ROW + extra + 8.0;
        card(c, &theme, rect(x, y, right, y + list_height));
        label(
            c,
            "我的分区",
            rect(x + 22.0, y + 17.0, right - 175.0, y + 44.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.settings_button(
            c,
            index,
            rect(right - 145.0, y + 15.0, right - 20.0, y + 49.0),
            SettingsButton {
                label: "新建分区",
                icon: Some(Glyph::Plus),
                kind: ButtonKind::Primary,
            },
            SettingsAction::NewPartition,
            false,
        );
        divider(c, &theme, x + 20.0, y + PARTITION_HEADER, right - 20.0);
        let mut row_y = y + PARTITION_HEADER;
        for partition in &partitions {
            let deleting = self.settings_ui.delete_confirm == Some(partition.id);
            let renaming = self.settings_ui.rename == Some(partition.id);
            if deleting {
                c.round_rect(
                    rect(
                        x + 10.0,
                        row_y + 5.0,
                        right - 10.0,
                        row_y + PARTITION_ROW + 58.0,
                    ),
                    7.0,
                    theme.settings_danger_bg,
                );
            }
            let glyph = if partition.kind == PartitionKind::Folder {
                Glyph::Folder
            } else {
                Glyph::Grid4
            };
            c.round_rect(
                rect(x + 20.0, row_y + 23.0, x + 62.0, row_y + 65.0),
                9.0,
                if partition.kind == PartitionKind::Folder {
                    theme.badge_folder_bg
                } else {
                    theme.badge_virtual_bg
                },
            );
            c.glyph(
                glyph,
                rect(x + 30.0, row_y + 33.0, x + 52.0, row_y + 55.0),
                if partition.kind == PartitionKind::Folder {
                    hex("#E6922A")
                } else {
                    theme.accent
                },
                1.6,
            );
            if renaming {
                let input = rect(x + 76.0, row_y + 13.0, right - 187.0, row_y + 48.0);
                c.round_rect(input, 5.0, theme.settings_control_bg);
                c.stroke_round_rect(input, 5.0, 1.4, theme.accent);
                self.settings_hit(index, input, SettingsAction::FocusEdit(RENAME_EDIT));
                self.settings_button(
                    c,
                    index,
                    rect(right - 176.0, row_y + 15.0, right - 139.0, row_y + 46.0),
                    SettingsButton {
                        label: "",
                        icon: Some(Glyph::Check),
                        kind: ButtonKind::Ghost,
                    },
                    SettingsAction::RenameSave,
                    false,
                );
                self.settings_button(
                    c,
                    index,
                    rect(right - 137.0, row_y + 15.0, right - 100.0, row_y + 46.0),
                    SettingsButton {
                        label: "",
                        icon: Some(Glyph::Close),
                        kind: ButtonKind::Ghost,
                    },
                    SettingsAction::RenameCancel,
                    false,
                );
            } else {
                let name_right = right - 202.0;
                label(
                    c,
                    &partition.title,
                    rect(x + 77.0, row_y + 15.0, name_right, row_y + 42.0),
                    14.0,
                    FontWeight::SemiBold,
                    theme.ink,
                );
                self.settings_button(
                    c,
                    index,
                    rect(right - 185.0, row_y + 16.0, right - 151.0, row_y + 48.0),
                    SettingsButton {
                        label: "",
                        icon: Some(Glyph::Pencil),
                        kind: ButtonKind::Ghost,
                    },
                    SettingsAction::Rename(partition.id),
                    false,
                );
                if partition.id != 1 {
                    self.settings_button(
                        c,
                        index,
                        rect(right - 147.0, row_y + 16.0, right - 113.0, row_y + 48.0),
                        SettingsButton {
                            label: "",
                            icon: Some(Glyph::Trash),
                            kind: ButtonKind::Ghost,
                        },
                        SettingsAction::DeleteConfirm(partition.id),
                        false,
                    );
                }
            }
            self.settings_toggle(
                c,
                index,
                rect(right - 67.0, row_y + 22.0, right - 23.0, row_y + 46.0),
                !partition.hidden,
                SettingsAction::TogglePartition(partition.id),
                false,
            );
            let badge_text = if partition.id == 1 {
                "桌面"
            } else if partition.kind == PartitionKind::Folder {
                "文件夹"
            } else {
                "虚拟分区"
            };
            widgets::draw_badge(
                c,
                &theme,
                rect(x + 77.0, row_y + 48.0, x + 143.0, row_y + 69.0),
                badge_text,
                if partition.kind == PartitionKind::Folder {
                    theme.badge_folder_bg
                } else {
                    theme.badge_virtual_bg
                },
            );
            let detail = if let Some(path) = &partition.target_path {
                self.display_demo_path(path)
            } else if partition.id == 1 {
                "桌面文件与快捷方式".to_owned()
            } else {
                let count = self.files.get(&partition.id).map_or(0, Vec::len);
                format!("{count} 个项目")
            };
            label(
                c,
                &detail,
                rect(x + 154.0, row_y + 45.0, right - 83.0, row_y + 73.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            if deleting {
                label(
                    c,
                    "删除此分区？其中的文件会保留。",
                    rect(x + 77.0, row_y + 85.0, right - 185.0, row_y + 118.0),
                    12.0,
                    FontWeight::Medium,
                    theme.settings_danger,
                );
                self.settings_button(
                    c,
                    index,
                    rect(right - 180.0, row_y + 87.0, right - 111.0, row_y + 120.0),
                    SettingsButton {
                        label: "取消",
                        icon: None,
                        kind: ButtonKind::Secondary,
                    },
                    SettingsAction::DeleteCancel,
                    false,
                );
                self.settings_button(
                    c,
                    index,
                    rect(right - 102.0, row_y + 87.0, right - 23.0, row_y + 120.0),
                    SettingsButton {
                        label: "删除",
                        icon: Some(Glyph::Trash),
                        kind: ButtonKind::Danger,
                    },
                    SettingsAction::DeletePartition(partition.id),
                    false,
                );
                row_y += 64.0;
            }
            row_y += PARTITION_ROW;
            if partition.id != partitions.last().map_or(0, |last| last.id) {
                divider(c, &theme, x + 77.0, row_y, right - 20.0);
            }
        }
        if partitions.is_empty() {
            label(
                c,
                "创建一个分区，开始整理桌面",
                rect(x + 22.0, y + 62.0, right - 22.0, y + 97.0),
                13.0,
                FontWeight::Regular,
                theme.muted,
            );
        }
        let layout_y = y + list_height + 16.0;
        card(c, &theme, rect(x, layout_y, right, layout_y + 316.0));
        label(
            c,
            "布局与外观",
            rect(x + 22.0, layout_y + 17.0, right - 22.0, layout_y + 45.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "锁定桌面布局",
            rect(x + 22.0, layout_y + 62.0, right - 85.0, layout_y + 87.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        label(
            c,
            "防止意外移动或调整分区大小",
            rect(x + 22.0, layout_y + 87.0, right - 85.0, layout_y + 109.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.settings_toggle(
            c,
            index,
            rect(right - 66.0, layout_y + 72.0, right - 22.0, layout_y + 96.0),
            self.config.layout_locked,
            SettingsAction::ToggleLayoutLock,
            false,
        );
        divider(c, &theme, x + 22.0, layout_y + 125.0, right - 22.0);
        label(
            c,
            "卡片不透明度",
            rect(x + 22.0, layout_y + 140.0, right - 95.0, layout_y + 165.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        label(
            c,
            &format!("{}%", (self.config.panel_opacity * 100.0).round() as i32),
            rect(
                right - 82.0,
                layout_y + 140.0,
                right - 22.0,
                layout_y + 165.0,
            ),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        self.settings_slider(
            c,
            index,
            rect(x + 22.0, layout_y + 174.0, right - 22.0, layout_y + 194.0),
            (self.config.panel_opacity - 0.20) / 0.80,
            SettingsSlider::Opacity,
        );
        label(
            c,
            "左侧工作区比例",
            rect(x + 22.0, layout_y + 211.0, right - 95.0, layout_y + 237.0),
            13.0,
            FontWeight::Medium,
            theme.ink,
        );
        label(
            c,
            &format!("{}%", (self.config.left_ratio * 100.0).round() as i32),
            rect(
                right - 82.0,
                layout_y + 211.0,
                right - 22.0,
                layout_y + 237.0,
            ),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        self.settings_slider(
            c,
            index,
            rect(x + 22.0, layout_y + 246.0, right - 22.0, layout_y + 266.0),
            (self.config.left_ratio - 0.20) / 0.65,
            SettingsSlider::Ratio,
        );
        label(
            c,
            "20%",
            rect(x + 22.0, layout_y + 269.0, x + 75.0, layout_y + 292.0),
            10.0,
            FontWeight::Regular,
            theme.dimmed,
        );
        label(
            c,
            "85%",
            rect(
                right - 56.0,
                layout_y + 269.0,
                right - 22.0,
                layout_y + 292.0,
            ),
            10.0,
            FontWeight::Regular,
            theme.dimmed,
        );
        let theme_y = layout_y + 332.0;
        card(c, &theme, rect(x, theme_y, right, theme_y + 100.0));
        label(
            c,
            "主题",
            rect(x + 22.0, theme_y + 13.0, right - 22.0, theme_y + 37.0),
            14.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "选择浅色、深色或跟随系统",
            rect(x + 22.0, theme_y + 47.0, right - 298.0, theme_y + 78.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        let segmented = rect(right - 284.0, theme_y + 41.0, right - 22.0, theme_y + 79.0);
        let active = match self.config.theme_mode {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
        };
        let focused = self.panes[index]
            .focused
            .as_ref()
            .is_some_and(|action| matches!(action, Action::Settings(SettingsAction::Theme(_))));
        widgets::draw_segmented_switch(
            c,
            &theme,
            segmented,
            &["跟随系统", "浅色", "深色"],
            active,
            WidgetState {
                focused,
                ..Default::default()
            },
        );
        for option in 0..3 {
            let left = segmented.left + segmented.width() / 3.0 * option as f32;
            self.settings_hit(
                index,
                rect(
                    left,
                    segmented.top,
                    left + segmented.width() / 3.0,
                    segmented.bottom,
                ),
                SettingsAction::Theme(option),
            );
        }
        let reset_y = theme_y + 116.0;
        self.settings_button(
            c,
            index,
            rect(x, reset_y, x + 160.0, reset_y + 35.0),
            SettingsButton {
                label: "恢复默认布局",
                icon: Some(Glyph::Refresh),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::ResetLayout,
            false,
        );
        label(
            c,
            "保留分区内容，重新排列桌面",
            rect(x + 176.0, reset_y, right - 8.0, reset_y + 35.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        Ok(list_height + 516.0)
    }

    pub(super) fn partition_edit_specs(&self, _width: f32) -> Result<Vec<EditSpec>> {
        let Some(id) = self.settings_ui.rename else {
            return Ok(Vec::new());
        };
        let (x, y, right) = self.settings_origin();
        let partitions = self.store.partitions()?;
        let mut row_y = y + PARTITION_HEADER;
        for partition in partitions {
            if partition.id == id {
                return Ok(vec![EditSpec {
                    id: RENAME_EDIT,
                    bounds: rect(x + 85.0, row_y + 20.0, right - 195.0, row_y + 43.0),
                    value: self.settings_ui.rename_text.clone(),
                    cue: "分区名称",
                    limit: 100,
                    modal: false,
                }]);
            }
            row_y += PARTITION_ROW;
            if self.settings_ui.delete_confirm == Some(partition.id) {
                row_y += 64.0;
            }
        }
        Ok(Vec::new())
    }

    pub(super) fn draw_partition_modal(
        &mut self,
        c: &mut Canvas,
        index: usize,
        width: f32,
        height: f32,
    ) -> Result<()> {
        let theme = self.theme();
        let r = modal_rect(width, height);
        c.fill_rect(rect(0.0, 0.0, width, height), [0.0, 0.0, 0.0, 0.32]);
        c.round_rect(
            rect(r.left - 4.0, r.top + 5.0, r.right + 4.0, r.bottom + 8.0),
            14.0,
            [0.0, 0.0, 0.0, 0.12],
        );
        card(c, &theme, r);
        label(
            c,
            "新建分区",
            rect(r.left + 28.0, r.top + 23.0, r.right - 65.0, r.top + 56.0),
            21.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.settings_button(
            c,
            index,
            rect(r.right - 55.0, r.top + 22.0, r.right - 23.0, r.top + 54.0),
            SettingsButton {
                label: "",
                icon: Some(Glyph::Close),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::CancelModal,
            false,
        );
        label(
            c,
            "名称",
            rect(r.left + 28.0, r.top + 72.0, r.right - 28.0, r.top + 96.0),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        let input = rect(r.left + 24.0, r.top + 99.0, r.right - 24.0, r.top + 139.0);
        c.round_rect(input, 6.0, theme.settings_control_bg);
        c.stroke_round_rect(input, 6.0, 1.0, theme.settings_control_border);
        self.settings_hit(index, input, SettingsAction::FocusEdit(NEW_NAME_EDIT));
        let (folder_kind, folder, error, name) = self
            .settings_ui
            .new_partition
            .as_ref()
            .map(|modal| {
                (
                    modal.folder_kind,
                    modal.folder.clone(),
                    modal.error.clone(),
                    modal.name.clone(),
                )
            })
            .unwrap_or_default();
        label(
            c,
            "分区类型",
            rect(r.left + 28.0, r.top + 154.0, r.right - 28.0, r.top + 178.0),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        let segment = rect(r.left + 24.0, r.top + 184.0, r.right - 24.0, r.top + 224.0);
        widgets::draw_segmented_switch(
            c,
            &theme,
            segment,
            &["虚拟分区", "文件夹分区"],
            usize::from(folder_kind),
            WidgetState::default(),
        );
        self.settings_hit(
            index,
            rect(
                segment.left,
                segment.top,
                segment.left + segment.width() / 2.0,
                segment.bottom,
            ),
            SettingsAction::NewPartitionKind(0),
        );
        self.settings_hit(
            index,
            rect(
                segment.left + segment.width() / 2.0,
                segment.top,
                segment.right,
                segment.bottom,
            ),
            SettingsAction::NewPartitionKind(1),
        );
        if folder_kind {
            let folder_label = folder
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| "选择要绑定的文件夹".to_owned());
            self.settings_button(
                c,
                index,
                rect(r.left + 24.0, r.top + 240.0, r.right - 24.0, r.top + 279.0),
                SettingsButton {
                    label: &folder_label,
                    icon: Some(Glyph::Folder),
                    kind: ButtonKind::Secondary,
                },
                SettingsAction::NewPartitionFolder,
                false,
            );
            label(
                c,
                "分区会显示此文件夹中的文件",
                rect(r.left + 28.0, r.top + 284.0, r.right - 28.0, r.top + 305.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
        } else {
            wrapped(
                c,
                "拖入文件或快捷方式，把相关内容集中在一起。",
                rect(r.left + 28.0, r.top + 244.0, r.right - 28.0, r.top + 291.0),
                12.0,
                theme.muted,
            );
        }
        if !error.is_empty() {
            label(
                c,
                &error,
                rect(r.left + 28.0, r.top + 310.0, r.right - 28.0, r.top + 339.0),
                11.0,
                FontWeight::Regular,
                theme.settings_danger,
            );
        }
        divider(c, &theme, r.left + 24.0, r.top + 349.0, r.right - 24.0);
        self.settings_button(
            c,
            index,
            rect(
                r.right - 205.0,
                r.top + 363.0,
                r.right - 122.0,
                r.top + 397.0,
            ),
            SettingsButton {
                label: "取消",
                icon: None,
                kind: ButtonKind::Secondary,
            },
            SettingsAction::CancelModal,
            false,
        );
        let valid = !name.trim().is_empty()
            && name.chars().count() <= 100
            && (!folder_kind || folder.as_ref().is_some_and(|path| path.is_dir()));
        self.settings_button(
            c,
            index,
            rect(
                r.right - 111.0,
                r.top + 363.0,
                r.right - 24.0,
                r.top + 397.0,
            ),
            SettingsButton {
                label: "创建",
                icon: Some(Glyph::Plus),
                kind: ButtonKind::Primary,
            },
            SettingsAction::CreatePartition,
            !valid,
        );
        Ok(())
    }

    pub(super) fn commit_partition_rename(&mut self) -> Result<()> {
        let Some(id) = self.settings_ui.rename else {
            return Ok(());
        };
        let value = self
            .controls
            .get(&RENAME_EDIT)
            .map(|edit| text(*edit))
            .unwrap_or_else(|| self.settings_ui.rename_text.clone());
        let trimmed = value.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 100 {
            self.status = "分区名称需要 1 到 100 个字符".to_owned();
            if let Some(edit) = self.controls.get(&RENAME_EDIT) {
                unsafe {
                    let _ = SetFocus(Some(*edit));
                }
            }
            return Err(anyhow!("分区名称需要 1 到 100 个字符"));
        }
        if let Some(mut partition) = self
            .store
            .partitions()?
            .into_iter()
            .find(|partition| partition.id == id)
        {
            partition.title = trimmed.to_owned();
            self.store.save_partition(&partition)?;
            self.refresh_partitions_cache()?;
            if let Some(hwnd) = self.window(PART + id as isize) {
                set_text(hwnd, trimmed);
                self.invalidate_hwnd(hwnd);
            }
        }
        self.settings_ui.rename = None;
        self.settings_ui.rename_text.clear();
        self.build_settings()?;
        self.invalidate_settings();
        Ok(())
    }

    pub(super) fn partition_settings_action(&mut self, action: &SettingsAction) -> Result<bool> {
        match action {
            SettingsAction::NewPartition => {
                self.save_settings_edits()?;
                self.settings_page = 1;
                self.settings_ui.new_partition = Some(NewPartition::default());
                self.settings_ui.rename = None;
                self.settings_ui.delete_confirm = None;
                self.open_settings()?;
                self.build_settings()?;
                if let Some(edit) = self.controls.get(&NEW_NAME_EDIT) {
                    unsafe {
                        let _ = SetFocus(Some(*edit));
                    }
                }
            }
            SettingsAction::NewPartitionKind(kind) => {
                if let Some(modal) = self.settings_ui.new_partition.as_mut() {
                    modal.folder_kind = *kind == 1;
                    modal.error.clear();
                }
            }
            SettingsAction::NewPartitionFolder => {
                if let Some(hwnd) = self.window(SETTINGS) {
                    self.settings_ui.modal_guard = true;
                    let folder = pick_file(hwnd, true);
                    self.settings_ui.modal_guard = false;
                    if let Some(folder) = folder
                        && let Some(modal) = self.settings_ui.new_partition.as_mut()
                    {
                        modal.folder = Some(folder);
                        modal.error.clear();
                    }
                }
            }
            SettingsAction::CancelModal => {
                self.settings_ui.new_partition = None;
                self.build_settings()?;
                self.focus_settings_window();
            }
            SettingsAction::CreatePartition => {
                if let Some(edit) = self.controls.get(&NEW_NAME_EDIT)
                    && let Some(modal) = self.settings_ui.new_partition.as_mut()
                {
                    modal.name = text(*edit);
                }
                let Some(modal) = self.settings_ui.new_partition.as_mut() else {
                    return Ok(true);
                };
                let title = modal.name.trim().to_owned();
                if title.is_empty() || title.chars().count() > 100 {
                    modal.error = "请输入 1 到 100 个字符的分区名称".to_owned();
                    return Ok(true);
                }
                if modal.folder_kind && !modal.folder.as_ref().is_some_and(|folder| folder.is_dir())
                {
                    modal.error = "请选择一个可用的文件夹".to_owned();
                    return Ok(true);
                }
                let kind = if modal.folder_kind {
                    PartitionKind::Folder
                } else {
                    PartitionKind::Virtual
                };
                let folder = modal
                    .folder
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned());
                let mut visible = self
                    .store
                    .partitions()?
                    .into_iter()
                    .filter(|part| !part.hidden)
                    .collect::<Vec<_>>();
                let occupied = visible
                    .iter()
                    .map(|part| layout::PartitionBox {
                        rect: partition::local_partition_rect(part),
                        collapsed: part.collapsed,
                    })
                    .collect::<Vec<_>>();
                let (updated, slot) = layout::place_new_partition(&occupied, self.workspace());
                for (part, bounds) in visible.iter_mut().zip(updated) {
                    if partition::local_partition_rect(part) != bounds {
                        partition::apply_rect(part, bounds);
                        self.store.save_partition(part)?;
                    }
                }
                let mut partition = self.store.add_partition(
                    &title,
                    kind,
                    if kind == PartitionKind::Folder {
                        folder.as_deref()
                    } else {
                        None
                    },
                )?;
                partition::apply_rect(&mut partition, slot);
                self.store.save_partition(&partition)?;
                self.settings_ui.new_partition = None;
                self.settings_ui.scroll[1] = (PARTITION_HEADER
                    + (self.store.partitions()?.len().saturating_sub(1)) as f32 * PARTITION_ROW
                    - 100.0)
                    .max(0.0);
                self.populate_folder_cache_for(&partition);
                self.refresh_files()?;
                self.sync_partition_panes()?;
                self.queue_refresh();
                self.build_settings()?;
                self.focus_settings_window();
                self.status = format!("已创建分区「{}」", partition.title);
            }
            SettingsAction::Rename(id) => {
                self.save_settings_edits()?;
                if let Some(partition) = self
                    .store
                    .partitions()?
                    .into_iter()
                    .find(|partition| partition.id == *id)
                {
                    self.settings_page = 1;
                    self.settings_ui.rename = Some(*id);
                    self.settings_ui.rename_text = partition.title;
                    self.settings_ui.delete_confirm = None;
                    self.scroll_to_partition(*id)?;
                    self.open_settings()?;
                    self.build_settings()?;
                    if let Some(edit) = self.controls.get(&RENAME_EDIT) {
                        unsafe {
                            let _ = SetFocus(Some(*edit));
                            SendMessageW(*edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                        }
                    }
                }
            }
            SettingsAction::RenameSave => self.commit_partition_rename()?,
            SettingsAction::RenameCancel => {
                self.settings_ui.rename = None;
                self.settings_ui.rename_text.clear();
                self.build_settings()?;
                self.focus_settings_window();
            }
            SettingsAction::DeleteConfirm(id) => {
                if *id == 1 {
                    self.status = "桌面分区会一直保留".to_owned();
                    return Ok(true);
                }
                if self
                    .store
                    .partitions()?
                    .iter()
                    .any(|partition| partition.id == *id)
                {
                    self.save_settings_edits()?;
                    self.settings_page = 1;
                    self.settings_ui.rename = None;
                    self.settings_ui.delete_confirm = Some(*id);
                    self.scroll_to_partition(*id)?;
                    self.open_settings()?;
                    self.build_settings()?;
                }
            }
            SettingsAction::DeletePartition(id) => {
                if *id != 1 && self.settings_ui.delete_confirm == Some(*id) {
                    self.store.delete_partition(*id)?;
                    self.settings_ui.delete_confirm = None;
                    self.files.remove(id);
                    self.folder_cache.remove(id);
                    self.sync_partition_panes()?;
                    self.refresh_files()?;
                    self.build_settings()?;
                    self.status = "已删除分区，文件仍保留在原来的位置".to_owned();
                }
            }
            SettingsAction::DeleteCancel => {
                self.settings_ui.delete_confirm = None;
                self.build_settings()?;
            }
            SettingsAction::TogglePartition(id) => {
                if let Some(mut partition) = self
                    .store
                    .partitions()?
                    .into_iter()
                    .find(|partition| partition.id == *id)
                {
                    partition.hidden = !partition.hidden;
                    self.store.save_partition(&partition)?;
                    if !partition.hidden {
                        let mut visible = self
                            .store
                            .partitions()?
                            .into_iter()
                            .filter(|part| !part.hidden)
                            .collect::<Vec<_>>();
                        let active = visible.iter().position(|part| part.id == *id);
                        let occupied = visible
                            .iter()
                            .map(|part| layout::PartitionBox {
                                rect: partition::local_partition_rect(part),
                                collapsed: part.collapsed,
                            })
                            .collect::<Vec<_>>();
                        let updated = layout::resolve_non_overlapping_layout(
                            &occupied,
                            active,
                            None,
                            None,
                            self.workspace(),
                        );
                        for (part, bounds) in visible.iter_mut().zip(updated) {
                            if partition::local_partition_rect(part) != bounds {
                                partition::apply_rect(part, bounds);
                                self.store.save_partition(part)?;
                            }
                        }
                    }
                    self.sync_partition_panes()?;
                }
            }
            SettingsAction::ToggleLayoutLock => {
                self.config.layout_locked = !self.config.layout_locked;
                self.config.save(&self.paths)?;
            }
            SettingsAction::ResetLayout => {
                self.reset_default_layout()?;
                self.status = "已恢复默认布局".to_owned();
            }
            SettingsAction::Theme(option) => {
                self.config.theme_mode = match option {
                    1 => ThemeMode::Light,
                    2 => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                self.config.save(&self.paths)?;
                self.refresh_theme();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn scroll_to_partition(&mut self, id: i64) -> Result<()> {
        if let Some(position) = self
            .store
            .partitions()?
            .iter()
            .position(|partition| partition.id == id)
        {
            let top = PARTITION_HEADER + position as f32 * PARTITION_ROW;
            let bottom = top
                + PARTITION_ROW
                + if self.settings_ui.delete_confirm == Some(id) {
                    64.0
                } else {
                    0.0
                };
            let viewport_height = self.settings_ui.viewport.height().max(320.0);
            if top < self.settings_ui.scroll[1] {
                self.settings_ui.scroll[1] = top;
            }
            if bottom > self.settings_ui.scroll[1] + viewport_height {
                self.settings_ui.scroll[1] = (bottom - viewport_height + 12.0).max(0.0);
            }
        }
        Ok(())
    }
}
