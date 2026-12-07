use super::*;

const CALENDAR_OPTIONS_H: f32 = 204.0;
const CALENDAR_HOLIDAY_H: f32 = 216.0;

impl App {
    pub(super) fn draw_calendar_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        _width: f32,
    ) -> Result<f32> {
        let theme = self.theme();
        let (x, y, right) = self.settings_origin();
        card(c, &theme, rect(x, y, right, y + CALENDAR_OPTIONS_H));
        label(
            c,
            "日历显示",
            rect(x + 22.0, y + 15.0, right - 22.0, y + 44.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        let preferences = [
            (
                "显示农历",
                "在日期下方显示农历",
                self.config.show_lunar,
                SettingsAction::ToggleLunar,
            ),
            (
                "显示节气",
                "显示二十四节气名称",
                self.config.show_solar_terms,
                SettingsAction::ToggleTerms,
            ),
            (
                "周一作为每周第一天",
                "按周一至周日排列日历",
                self.config.week_starts_monday,
                SettingsAction::ToggleWeekStart,
            ),
        ];
        for (row, (title, subtitle, enabled, action)) in preferences.into_iter().enumerate() {
            let top = y + 49.0 + row as f32 * 49.0;
            label(
                c,
                title,
                rect(x + 22.0, top, right - 93.0, top + 24.0),
                13.0,
                FontWeight::Medium,
                theme.ink,
            );
            label(
                c,
                subtitle,
                rect(x + 22.0, top + 23.0, right - 93.0, top + 42.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            self.settings_toggle(
                c,
                index,
                rect(right - 66.0, top + 10.0, right - 22.0, top + 34.0),
                enabled,
                action,
                false,
            );
            if row != 2 {
                divider(c, &theme, x + 22.0, top + 47.0, right - 22.0);
            }
        }
        let holidays_y = y + CALENDAR_OPTIONS_H + 16.0;
        card(
            c,
            &theme,
            rect(x, holidays_y, right, holidays_y + CALENDAR_HOLIDAY_H),
        );
        label(
            c,
            "节假日数据",
            rect(
                x + 22.0,
                holidays_y + 15.0,
                right - 157.0,
                holidays_y + 44.0,
            ),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.settings_button(
            c,
            index,
            rect(
                right - 129.0,
                holidays_y + 15.0,
                right - 21.0,
                holidays_y + 47.0,
            ),
            SettingsButton {
                label: "立即同步",
                icon: Some(Glyph::Refresh),
                kind: ButtonKind::Secondary,
            },
            SettingsAction::SyncHolidays,
            self.offline || self.preview,
        );
        let current_year = Local::now().year();
        let statuses = self.store.holiday_statuses()?;
        let years = [current_year, current_year + 1];
        for (row, year) in years.into_iter().enumerate() {
            let top = holidays_y + 58.0 + row as f32 * 64.0;
            let status = statuses.iter().find(|status| status.year == year);
            label(
                c,
                &format!("{year} 年"),
                rect(x + 22.0, top, x + 103.0, top + 25.0),
                14.0,
                FontWeight::SemiBold,
                theme.ink,
            );
            let (badge, badge_color) = match status.map(|status| status.status.as_str()) {
                Some("ready") => ("已同步", theme.accent_soft),
                Some("not_published") => ("尚未公布", theme.hover_fill),
                Some("error") => ("同步失败", theme.settings_danger_bg),
                _ => ("待同步", theme.hover_fill),
            };
            widgets::draw_badge(
                c,
                &theme,
                rect(x + 107.0, top + 1.0, x + 179.0, top + 24.0),
                badge,
                badge_color,
            );
            let description = status
                .and_then(|status| status.last_success.as_ref())
                .map(|time| format!("最近同步：{}", display_sync_time(time)))
                .unwrap_or_else(|| {
                    if status.is_some_and(|status| status.status == "not_published") {
                        "官方公告发布后将更新".to_owned()
                    } else {
                        "联网同步后可离线查看".to_owned()
                    }
                });
            label(
                c,
                &description,
                rect(x + 22.0, top + 29.0, right - 25.0, top + 51.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            if let Some(paper) = status.and_then(|status| status.papers.first()) {
                self.settings_button(
                    c,
                    index,
                    rect(right - 132.0, top - 1.0, right - 22.0, top + 29.0),
                    SettingsButton {
                        label: "官方公告",
                        icon: Some(Glyph::ChevronRight),
                        kind: ButtonKind::Ghost,
                    },
                    SettingsAction::OpenLink(paper.clone()),
                    false,
                );
            }
            if row == 0 {
                divider(c, &theme, x + 22.0, top + 59.0, right - 22.0);
            }
        }
        label(
            c,
            "以国务院公布的放假调休安排为准",
            rect(
                x + 22.0,
                holidays_y + 187.0,
                right - 22.0,
                holidays_y + 208.0,
            ),
            10.0,
            FontWeight::Regular,
            theme.dimmed,
        );
        let colors_y = holidays_y + CALENDAR_HOLIDAY_H + 16.0;
        card(c, &theme, rect(x, colors_y, right, colors_y + 265.0));
        label(
            c,
            "颜色标记名称",
            rect(x + 22.0, colors_y + 15.0, right - 22.0, colors_y + 44.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "为 8 种日期标记命名，按 Enter 或移开焦点即可保存",
            rect(x + 22.0, colors_y + 43.0, right - 22.0, colors_y + 67.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        let column_width = (right - x - 62.0) / 2.0;
        for (position, color) in PALETTE.iter().enumerate() {
            let col = position % 2;
            let row = position / 2;
            let left = x + 22.0 + col as f32 * (column_width + 18.0);
            let top = colors_y + 78.0 + row as f32 * 43.0;
            c.fill_circle(left + 11.0, top + 16.0, 9.0, hex(color));
            let input = rect(left + 32.0, top, left + column_width, top + 34.0);
            c.round_rect(input, 5.0, theme.settings_control_bg);
            let action = SettingsAction::FocusEdit(LABEL_EDIT + position as u32);
            let state = self.settings_state(index, &action, false);
            c.stroke_round_rect(
                input,
                5.0,
                if state.focused { 1.6 } else { 1.0 },
                if state.focused {
                    theme.accent
                } else {
                    theme.settings_control_border
                },
            );
            self.settings_hit(index, input, action);
        }
        Ok(CALENDAR_OPTIONS_H + CALENDAR_HOLIDAY_H + 329.0)
    }

    pub(super) fn calendar_edit_specs(&self, width: f32) -> Result<Vec<EditSpec>> {
        let x = SIDEBAR + 32.0;
        let right = width - 32.0;
        let top = CONTENT_TOP - self.settings_ui.scroll[2]
            + CALENDAR_OPTIONS_H
            + 16.0
            + CALENDAR_HOLIDAY_H
            + 16.0;
        let column_width = (right - x - 62.0) / 2.0;
        Ok((0..8)
            .map(|position| {
                let left = x + 22.0 + (position % 2) as f32 * (column_width + 18.0);
                let y = top + 78.0 + (position / 2) as f32 * 43.0;
                EditSpec {
                    id: LABEL_EDIT + position as u32,
                    bounds: rect(left + 40.0, y + 6.0, left + column_width - 8.0, y + 29.0),
                    value: self.config.color_labels[position].clone(),
                    cue: "标记名称",
                    limit: 64,
                    modal: false,
                }
            })
            .collect())
    }

    pub(super) fn commit_color_label(&mut self, id: u32) -> Result<()> {
        let position = id.saturating_sub(LABEL_EDIT) as usize;
        if position >= 8 {
            return Ok(());
        }
        let Some(edit) = self.controls.get(&id).copied() else {
            return Ok(());
        };
        let value = text(edit);
        let label = value.trim();
        if label.is_empty() || label.chars().count() > 32 {
            set_text(edit, &self.config.color_labels[position]);
            self.status = "标记名称需要 1 到 32 个字符，已保留原名称".to_owned();
            self.invalidate();
            return Ok(());
        }
        if self.config.color_labels[position] != label {
            let previous =
                std::mem::replace(&mut self.config.color_labels[position], label.to_owned());
            if let Err(error) = self.config.save(&self.paths) {
                self.config.color_labels[position] = previous;
                return Err(error);
            }
            if value != label {
                set_text(edit, label);
            }
            self.status = "颜色标记名称已保存".to_owned();
            self.invalidate();
        }
        Ok(())
    }

    pub(super) fn calendar_settings_action(&mut self, action: &SettingsAction) -> Result<bool> {
        match action {
            SettingsAction::ToggleLunar => {
                self.config.show_lunar = !self.config.show_lunar;
                self.config.save(&self.paths)?;
            }
            SettingsAction::ToggleTerms => {
                self.config.show_solar_terms = !self.config.show_solar_terms;
                self.config.save(&self.paths)?;
            }
            SettingsAction::ToggleWeekStart => {
                self.config.week_starts_monday = !self.config.week_starts_monday;
                self.config.save(&self.paths)?;
            }
            SettingsAction::SyncHolidays => {
                self.status = "正在后台同步节假日数据…".to_owned();
                self.sync_year();
            }
            SettingsAction::OpenLink(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    let item = hr(host::shell_item_from_parsing_name(url))?;
                    hr(host::shell_open(&item))?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn display_sync_time(value: &str) -> String {
    value.chars().take(16).collect::<String>().replace('T', " ")
}
