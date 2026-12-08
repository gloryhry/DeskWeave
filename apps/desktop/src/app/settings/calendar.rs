use super::*;

const CALENDAR_OPTIONS_H: f32 = 253.0;
const CALENDAR_HOLIDAY_H: f32 = 216.0;
const CALENDAR_COLORS_H: f32 = 265.0;
const CALENDAR_GAP: f32 = 16.0;
const BATCH_RULE_ROW_H: f32 = 78.0;
const BATCH_DELETE_H: f32 = 112.0;

/// One source of truth for drawing, scroll extent and native color-label editors.
struct CalendarSettingsLayout {
    options: R,
    schedule: R,
    holidays: R,
    colors: R,
    batch: R,
    content_height: f32,
}

impl CalendarSettingsLayout {
    fn new(
        x: f32,
        y: f32,
        right: f32,
        mode: WorkScheduleMode,
        rules: usize,
        deleting: bool,
    ) -> Self {
        let options = rect(x, y, right, y + CALENDAR_OPTIONS_H);
        let schedule = rect(
            x,
            options.bottom + CALENDAR_GAP,
            right,
            options.bottom + CALENDAR_GAP + schedule_grid_top(mode) + 332.0,
        );
        let holidays = rect(
            x,
            schedule.bottom + CALENDAR_GAP,
            right,
            schedule.bottom + CALENDAR_GAP + CALENDAR_HOLIDAY_H,
        );
        let colors = rect(
            x,
            holidays.bottom + CALENDAR_GAP,
            right,
            holidays.bottom + CALENDAR_GAP + CALENDAR_COLORS_H,
        );
        let batch_height = 78.0
            + (rules.max(1) as f32 * BATCH_RULE_ROW_H)
            + if deleting { BATCH_DELETE_H } else { 0.0 };
        let batch = rect(
            x,
            colors.bottom + CALENDAR_GAP,
            right,
            colors.bottom + CALENDAR_GAP + batch_height,
        );
        Self {
            options,
            schedule,
            holidays,
            colors,
            batch,
            content_height: batch.bottom - y + 16.0,
        }
    }

    fn color_input(&self, position: usize) -> R {
        let column_width = (self.colors.width() - 62.0) / 2.0;
        let left = self.colors.left + 22.0 + (position % 2) as f32 * (column_width + 18.0);
        let top = self.colors.top + 78.0 + (position / 2) as f32 * 43.0;
        rect(left + 32.0, top, left + column_width, top + 34.0)
    }
}

fn schedule_grid_top(mode: WorkScheduleMode) -> f32 {
    match mode {
        WorkScheduleMode::BigSmallWeek => 292.0,
        WorkScheduleMode::SingleSunday => 184.0,
        _ => 170.0,
    }
}

impl App {
    pub(super) fn draw_calendar_settings(
        &mut self,
        c: &mut Canvas,
        index: usize,
        _width: f32,
    ) -> Result<f32> {
        let theme = self.theme();
        let (x, y, right) = self.settings_origin();
        let rules = self.store.batch_todo_rules()?;
        let layout = CalendarSettingsLayout::new(
            x,
            y,
            right,
            self.config.schedule.mode,
            rules.len(),
            self.settings_ui.batch_delete_confirm.is_some(),
        );
        card(c, &theme, layout.options);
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
                "显示节日",
                "节日当天以节日名替代农历和节气",
                self.config.show_festivals,
                SettingsAction::ToggleFestivals,
            ),
            (
                "周一作为每周第一天",
                "按周一至周日排列日历",
                self.config.week_starts_monday,
                SettingsAction::ToggleWeekStart,
            ),
        ];
        let count = preferences.len();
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
            if row + 1 != count {
                divider(c, &theme, x + 22.0, top + 47.0, right - 22.0);
            }
        }
        self.draw_schedule_settings(c, index, layout.schedule)?;
        let holidays_y = layout.holidays.top;
        card(c, &theme, layout.holidays);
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
        let colors_y = layout.colors.top;
        card(c, &theme, layout.colors);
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
        for (position, color) in PALETTE.iter().enumerate() {
            let input = layout.color_input(position);
            c.fill_circle(input.left - 21.0, input.top + 16.0, 9.0, hex(color));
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
        self.draw_batch_rules(c, index, layout.batch, &rules)?;
        Ok(layout.content_height)
    }

    pub(super) fn calendar_edit_specs(&self, width: f32) -> Result<Vec<EditSpec>> {
        let x = SIDEBAR + 32.0;
        let right = width - 32.0;
        let layout = CalendarSettingsLayout::new(
            x,
            CONTENT_TOP - self.settings_ui.scroll[2],
            right,
            self.config.schedule.mode,
            self.store.batch_todo_rules()?.len(),
            self.settings_ui.batch_delete_confirm.is_some(),
        );
        Ok((0..8)
            .map(|position| {
                let input = layout.color_input(position);
                EditSpec {
                    id: LABEL_EDIT + position as u32,
                    bounds: inset_edit(input),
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
            SettingsAction::ToggleFestivals => {
                self.config.show_festivals = !self.config.show_festivals;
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
            _ => return self.schedule_batch_action(action),
        }
        Ok(true)
    }
}

fn display_sync_time(value: &str) -> String {
    value.chars().take(16).collect::<String>().replace('T', " ")
}

impl App {
    pub(super) fn calendar_settings_content_height(&self) -> Result<f32> {
        Ok(CalendarSettingsLayout::new(
            0.0,
            0.0,
            440.0,
            self.config.schedule.mode,
            self.store.batch_todo_rules()?.len(),
            self.settings_ui.batch_delete_confirm.is_some(),
        )
        .content_height)
    }

    fn calendar_segment(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        labels: &[&str],
        active: usize,
        action: impl Fn(u32) -> SettingsAction,
    ) {
        let theme = self.theme();
        widgets::draw_segmented_switch(c, &theme, r, labels, active, WidgetState::default());
        for option in 0..labels.len() {
            let left = r.left + r.width() / labels.len() as f32 * option as f32;
            self.settings_hit(
                index,
                rect(
                    left,
                    r.top,
                    left + r.width() / labels.len() as f32,
                    r.bottom,
                ),
                action(option as u32),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn calendar_choice(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        title: &str,
        selected: bool,
        action: SettingsAction,
        disabled: bool,
    ) {
        self.settings_button(
            c,
            index,
            r,
            SettingsButton {
                label: title,
                icon: None,
                kind: if selected {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                },
            },
            action,
            disabled,
        );
    }

    fn draw_schedule_settings(&mut self, c: &mut Canvas, index: usize, r: R) -> Result<()> {
        let theme = self.theme();
        let schedule = self.config.schedule.clone();
        let left = r.left + 22.0;
        let right = r.right - 22.0;
        card(c, &theme, r);
        label(
            c,
            "工作与休息安排",
            rect(left, r.top + 15.0, right, r.top + 44.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        label(
            c,
            "手动排班优先，其次为官方调休，最后按工作制计算",
            rect(left, r.top + 45.0, right, r.top + 68.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        self.calendar_segment(
            c,
            index,
            rect(left, r.top + 80.0, right, r.top + 116.0),
            &["双休", "单休", "大小周", "按月自定义"],
            schedule_mode_index(schedule.mode),
            SettingsAction::ScheduleMode,
        );
        if matches!(
            schedule.mode,
            WorkScheduleMode::SingleSunday | WorkScheduleMode::BigSmallWeek
        ) {
            label(
                c,
                "固定休息日",
                rect(left, r.top + 132.0, left + 82.0, r.top + 163.0),
                12.0,
                FontWeight::Medium,
                theme.muted,
            );
            self.draw_schedule_weekdays(
                c,
                index,
                rect(left + 88.0, r.top + 132.0, right, r.top + 163.0),
                schedule.rest_weekday,
                None,
                false,
            );
        } else {
            label(
                c,
                if schedule.mode == WorkScheduleMode::CustomMonthly {
                    "以双休为基础，可在下方逐日自定义本月排班。"
                } else {
                    "默认周六、周日休息；下方可覆盖任何一天。"
                },
                rect(left, r.top + 128.0, right, r.top + 154.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
        }
        if schedule.mode == WorkScheduleMode::BigSmallWeek {
            label(
                c,
                "交替休息日",
                rect(left, r.top + 174.0, left + 82.0, r.top + 205.0),
                12.0,
                FontWeight::Medium,
                theme.muted,
            );
            self.draw_schedule_weekdays(
                c,
                index,
                rect(left + 88.0, r.top + 174.0, right, r.top + 205.0),
                schedule.alt_weekday,
                Some(schedule.rest_weekday),
                true,
            );
            let mid = (left + right) / 2.0;
            self.calendar_choice(
                c,
                index,
                rect(left, r.top + 218.0, mid - 5.0, r.top + 250.0),
                "本周为大周休",
                false,
                SettingsAction::ScheduleAnchor(true),
                false,
            );
            self.calendar_choice(
                c,
                index,
                rect(mid + 5.0, r.top + 218.0, right, r.top + 250.0),
                "本周为小周班",
                false,
                SettingsAction::ScheduleAnchor(false),
                false,
            );
            label(
                c,
                &format!(
                    "参考周：{} · 交替日{}",
                    schedule.anchor_date,
                    if schedule.anchor_is_off {
                        "休息"
                    } else {
                        "上班"
                    }
                ),
                rect(left, r.top + 256.0, right, r.top + 279.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
        }
        let grid_top = r.top + schedule_grid_top(schedule.mode);
        divider(c, &theme, left, grid_top - 10.0, right);
        let year = self.settings_ui.schedule_year;
        let month = self.settings_ui.schedule_month;
        self.calendar_choice(
            c,
            index,
            rect(left, grid_top, left + 30.0, grid_top + 30.0),
            "‹",
            false,
            SettingsAction::ScheduleMonth(-1),
            year == 1901 && month == 1,
        );
        self.calendar_choice(
            c,
            index,
            rect(left + 35.0, grid_top, left + 65.0, grid_top + 30.0),
            "›",
            false,
            SettingsAction::ScheduleMonth(1),
            year == 2100 && month == 12,
        );
        label(
            c,
            &format!("{year} 年 {month} 月"),
            rect(left + 78.0, grid_top, right - 101.0, grid_top + 30.0),
            14.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.calendar_choice(
            c,
            index,
            rect(right - 93.0, grid_top, right, grid_top + 30.0),
            "清除本月",
            false,
            SettingsAction::ClearScheduleMonth,
            false,
        );
        let view = CalendarService::month(
            year,
            month,
            Local::now().date_naive(),
            &self.store,
            &self.config,
        )?;
        let headers = weekday_headers(self.config.week_starts_monday);
        let cell_w = (right - left) / 7.0;
        for (col, header) in headers.iter().enumerate() {
            centered(
                c,
                header,
                rect(
                    left + col as f32 * cell_w,
                    grid_top + 36.0,
                    left + (col + 1) as f32 * cell_w,
                    grid_top + 58.0,
                ),
                11.0,
                theme.muted,
            );
        }
        for (position, cell) in view.cells.iter().enumerate() {
            let x = left + (position % 7) as f32 * cell_w;
            let y = grid_top + 62.0 + (position / 7) as f32 * 38.0;
            let day_rect = rect(x + 2.0, y, x + cell_w - 2.0, y + 34.0);
            let action = SettingsAction::ScheduleOverride(cell.date);
            let state = self.settings_state(index, &action, !cell.in_month);
            c.round_rect(
                day_rect,
                5.0,
                if !cell.in_month {
                    theme.hover_fill
                } else if state.hovered {
                    theme.settings_control_hover
                } else if cell.is_rest_day {
                    theme.holiday_off_bg
                } else {
                    theme.settings_control_bg
                },
            );
            c.stroke_round_rect(
                day_rect,
                5.0,
                if cell.schedule_override.is_some() || state.focused {
                    1.5
                } else {
                    1.0
                },
                if state.focused {
                    theme.accent
                } else if cell.schedule_override.is_some() {
                    theme.accent_border
                } else {
                    theme.settings_control_border
                },
            );
            let day_title = match &cell.badge {
                Some(DayBadgeKind::Off) => format!("{} 休", cell.date.day()),
                Some(DayBadgeKind::Work) => format!("{} 班", cell.date.day()),
                None => cell.date.day().to_string(),
            };
            centered(
                c,
                &day_title,
                rect(day_rect.left, y + 1.0, day_rect.right, y + 22.0),
                12.0,
                if !cell.in_month {
                    theme.dimmed
                } else if cell.is_rest_day {
                    theme.weekend_text
                } else {
                    theme.ink
                },
            );
            if cell.schedule_override.is_some() {
                centered(
                    c,
                    "手动",
                    rect(day_rect.left, y + 21.0, day_rect.right, y + 33.0),
                    9.0,
                    theme.accent,
                );
            }
            if cell.in_month {
                self.settings_hit(index, day_rect, action);
            }
        }
        label(
            c,
            "点击日期依次切换：默认 → 休 → 班 → 默认；描边表示手动设置",
            rect(left, grid_top + 296.0, right, grid_top + 323.0),
            10.0,
            FontWeight::Regular,
            theme.muted,
        );
        Ok(())
    }

    fn draw_schedule_weekdays(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        selected: u8,
        disabled_day: Option<u8>,
        alternate: bool,
    ) {
        let width = r.width() / 7.0;
        for day in 1..=7_u8 {
            let left = r.left + (day - 1) as f32 * width;
            self.calendar_choice(
                c,
                index,
                rect(left, r.top, left + width - 4.0, r.bottom),
                weekday_label(day),
                selected == day,
                if alternate {
                    SettingsAction::ScheduleAltWeekday(day)
                } else {
                    SettingsAction::ScheduleRestWeekday(day)
                },
                disabled_day == Some(day),
            );
        }
    }

    fn draw_batch_rules(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        rules: &[BatchTodoRule],
    ) -> Result<()> {
        let theme = self.theme();
        card(c, &theme, r);
        label(
            c,
            "批量待办",
            rect(r.left + 22.0, r.top + 15.0, r.right - 130.0, r.top + 44.0),
            16.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.settings_button(
            c,
            index,
            rect(r.right - 118.0, r.top + 16.0, r.right - 22.0, r.top + 48.0),
            SettingsButton {
                label: "新增规则",
                icon: Some(Glyph::Plus),
                kind: ButtonKind::Primary,
            },
            SettingsAction::NewBatchRule,
            false,
        );
        label(
            c,
            "按日期批量生成待办，编辑和删除均保留已完成记录",
            rect(r.left + 22.0, r.top + 48.0, r.right - 22.0, r.top + 70.0),
            11.0,
            FontWeight::Regular,
            theme.muted,
        );
        if rules.is_empty() {
            centered(
                c,
                "还没有批量规则，点击上方新增",
                rect(r.left + 22.0, r.top + 82.0, r.right - 22.0, r.bottom - 18.0),
                12.0,
                theme.dimmed,
            );
            return Ok(());
        }
        let mut top = r.top + 78.0;
        for rule in rules {
            divider(c, &theme, r.left + 22.0, top, r.right - 22.0);
            label(
                c,
                &rule.content,
                rect(r.left + 22.0, top + 9.0, r.right - 142.0, top + 34.0),
                13.0,
                FontWeight::Medium,
                theme.ink,
            );
            label(
                c,
                &batch_rule_summary(rule),
                rect(r.left + 22.0, top + 38.0, r.right - 22.0, top + 64.0),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
            self.calendar_choice(
                c,
                index,
                rect(r.right - 132.0, top + 9.0, r.right - 81.0, top + 39.0),
                "编辑",
                false,
                SettingsAction::EditBatchRule(rule.id),
                false,
            );
            self.calendar_choice(
                c,
                index,
                rect(r.right - 73.0, top + 9.0, r.right - 22.0, top + 39.0),
                "删除",
                false,
                SettingsAction::DeleteBatchConfirm(rule.id),
                false,
            );
            top += BATCH_RULE_ROW_H;
            if self.settings_ui.batch_delete_confirm == Some(rule.id) {
                c.round_rect(
                    rect(
                        r.left + 15.0,
                        top,
                        r.right - 15.0,
                        top + BATCH_DELETE_H - 10.0,
                    ),
                    7.0,
                    theme.settings_danger_bg,
                );
                label(
                    c,
                    "删除规则？已完成待办始终保留。",
                    rect(r.left + 26.0, top + 8.0, r.right - 26.0, top + 30.0),
                    12.0,
                    FontWeight::Medium,
                    theme.settings_danger,
                );
                label(
                    c,
                    "可选择保留全部待办，或同时移除该规则的未完成待办。",
                    rect(r.left + 26.0, top + 31.0, r.right - 26.0, top + 51.0),
                    10.0,
                    FontWeight::Regular,
                    theme.muted,
                );
                let buttons = rect(r.left + 26.0, top + 61.0, r.right - 26.0, top + 92.0);
                let w = (buttons.width() - 16.0) / 3.0;
                for (position, (title, action)) in [
                    (
                        "仅删除规则",
                        SettingsAction::DeleteBatchRule(rule.id, false),
                    ),
                    ("移除未完成", SettingsAction::DeleteBatchRule(rule.id, true)),
                    ("取消", SettingsAction::CancelBatchDelete),
                ]
                .into_iter()
                .enumerate()
                {
                    let x = buttons.left + position as f32 * (w + 8.0);
                    self.calendar_choice(
                        c,
                        index,
                        rect(x, buttons.top, x + w, buttons.bottom),
                        title,
                        false,
                        action,
                        false,
                    );
                }
                top += BATCH_DELETE_H;
            }
        }
        Ok(())
    }
}

fn schedule_mode_index(mode: WorkScheduleMode) -> usize {
    match mode {
        WorkScheduleMode::DoubleWeekend => 0,
        WorkScheduleMode::SingleSunday => 1,
        WorkScheduleMode::BigSmallWeek => 2,
        WorkScheduleMode::CustomMonthly => 3,
    }
}

fn weekday_label(day: u8) -> &'static str {
    ["一", "二", "三", "四", "五", "六", "日"]
        .get(day.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("?")
}

fn weekday_headers(monday: bool) -> [&'static str; 7] {
    if monday {
        ["一", "二", "三", "四", "五", "六", "日"]
    } else {
        ["日", "一", "二", "三", "四", "五", "六"]
    }
}

fn centered(c: &mut Canvas, value: &str, r: R, size: f32, color: Color) {
    c.text_styled(
        value,
        r,
        TextStyle {
            size,
            align: TextAlign::Center,
            valign: VAlign::Center,
            ..Default::default()
        },
        color,
    );
}

fn batch_rule_summary(rule: &BatchTodoRule) -> String {
    let pattern = match &rule.kind {
        BatchRuleKind::Dates(dates) => format!("多日期 · {} 天", dates.len()),
        BatchRuleKind::Weekly(days) => format!(
            "每周{}",
            days.iter()
                .map(|day| weekday_label(*day))
                .collect::<Vec<_>>()
                .join("、")
        ),
        BatchRuleKind::Monthly(days) => format!(
            "每月 {} 日",
            days.iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join("、")
        ),
    };
    format!("{pattern}  ·  {} 至 {}", rule.start_date, rule.end_date)
}

struct BatchModalLayout {
    panel: R,
    scale: f32,
    content: R,
    segment: R,
    body: R,
    start: R,
    end: R,
    status: R,
    cancel: R,
    save: R,
}

impl BatchModalLayout {
    fn new(width: f32, height: f32) -> Self {
        let panel_width = 600.0_f32.min((width - 40.0).max(280.0));
        let left = (width - panel_width) / 2.0;
        let panel_height = 432.0_f32.min((height - 16.0).max(360.0));
        let top = ((height - panel_height) / 2.0).max(8.0);
        let panel = rect(left, top, left + panel_width, top + panel_height);
        let scale = panel_height / 432.0;
        let y = |offset: f32| top + offset * scale;
        let x = left + 24.0;
        let right = panel.right - 24.0;
        let mid = (x + right) / 2.0;
        let footer_bottom = panel.bottom - 14.0;
        Self {
            panel,
            scale,
            content: rect(x, y(62.0), right, y(94.0)),
            segment: rect(x, y(102.0), right, y(132.0)),
            body: rect(x, y(140.0), right, y(290.0)),
            start: rect(x, y(314.0), mid - 10.0, y(344.0)),
            end: rect(mid + 10.0, y(314.0), right, y(344.0)),
            status: rect(x, y(350.0), right, y(373.0)),
            cancel: rect(
                right - 177.0,
                footer_bottom - 32.0 * scale,
                right - 94.0,
                footer_bottom,
            ),
            save: rect(
                right - 83.0,
                footer_bottom - 32.0 * scale,
                right,
                footer_bottom,
            ),
        }
    }

    fn y(&self, offset: f32) -> f32 {
        self.panel.top + offset * self.scale
    }
}

impl BatchTodoModal {
    fn new(today: NaiveDate) -> Self {
        Self {
            id: None,
            content: String::new(),
            kind: 0,
            dates: [today].into_iter().collect(),
            weekdays: [today.weekday().number_from_monday() as u8]
                .into_iter()
                .collect(),
            monthdays: [today.day() as u8].into_iter().collect(),
            start_date: today.to_string(),
            end_date: today
                .checked_add_months(chrono::Months::new(3))
                .unwrap_or(today)
                .to_string(),
            year: today.year(),
            month: today.month(),
            error: String::new(),
        }
    }

    fn from_rule(rule: BatchTodoRule) -> Self {
        let mut modal = Self::new(rule.start_date);
        modal.id = Some(rule.id);
        modal.content = rule.content;
        modal.start_date = rule.start_date.to_string();
        modal.end_date = rule.end_date.to_string();
        match rule.kind {
            BatchRuleKind::Dates(dates) => {
                modal.kind = 0;
                modal.dates = dates.into_iter().collect();
            }
            BatchRuleKind::Weekly(days) => {
                modal.kind = 1;
                modal.weekdays = days.into_iter().collect();
            }
            BatchRuleKind::Monthly(days) => {
                modal.kind = 2;
                modal.monthdays = days.into_iter().collect();
            }
        }
        modal
    }

    fn values(&self) -> Result<(BatchRuleKind, NaiveDate, NaiveDate, usize)> {
        let (kind, start, end) = match self.kind {
            0 => {
                let start = self.dates.first().copied().context("请至少选择一个日期")?;
                let end = self.dates.last().copied().context("请至少选择一个日期")?;
                (
                    BatchRuleKind::Dates(self.dates.iter().copied().collect()),
                    start,
                    end,
                )
            }
            1 | 2 => {
                let start = parse_batch_date(&self.start_date)?;
                let end = parse_batch_date(&self.end_date)?;
                let kind = if self.kind == 1 {
                    BatchRuleKind::Weekly(self.weekdays.iter().copied().collect())
                } else {
                    BatchRuleKind::Monthly(self.monthdays.iter().copied().collect())
                };
                (kind, start, end)
            }
            _ => return Err(anyhow!("无效的批量规则类型")),
        };
        let count = expand_batch_dates(&kind, start, end)?.len();
        if count == 0 {
            return Err(anyhow!("所选范围内没有可生成的日期"));
        }
        Ok((kind, start, end, count))
    }

    fn valid_content(&self) -> bool {
        !self.content.trim().is_empty() && self.content.trim().len() <= 65536
    }
}

impl App {
    pub(super) fn batch_edit_specs(&self, width: f32, height: f32) -> Vec<EditSpec> {
        let Some(modal) = &self.settings_ui.batch_rule else {
            return Vec::new();
        };
        let layout = BatchModalLayout::new(width, height);
        let mut specs = vec![EditSpec {
            id: BATCH_CONTENT_EDIT,
            bounds: inset_edit(layout.content),
            value: modal.content.clone(),
            cue: "输入要批量生成的待办内容",
            limit: 65536,
            modal: true,
        }];
        if modal.kind != 0 {
            specs.extend([
                EditSpec {
                    id: BATCH_START_EDIT,
                    bounds: inset_edit(layout.start),
                    value: modal.start_date.clone(),
                    cue: "YYYY-MM-DD",
                    limit: 10,
                    modal: true,
                },
                EditSpec {
                    id: BATCH_END_EDIT,
                    bounds: inset_edit(layout.end),
                    value: modal.end_date.clone(),
                    cue: "YYYY-MM-DD",
                    limit: 10,
                    modal: true,
                },
            ]);
        }
        specs
    }

    fn batch_input_frame(&mut self, c: &mut Canvas, index: usize, r: R, id: u32) {
        let theme = self.theme();
        let action = SettingsAction::FocusEdit(id);
        let state = self.settings_state(index, &action, false);
        c.round_rect(r, 6.0, theme.settings_control_bg);
        c.stroke_round_rect(
            r,
            6.0,
            if state.focused { 1.6 } else { 1.0 },
            if state.focused {
                theme.accent
            } else {
                theme.settings_control_border
            },
        );
        self.settings_hit(index, r, action);
    }

    fn batch_grid_choice(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        title: &str,
        selected: bool,
        action: SettingsAction,
    ) {
        let theme = self.theme();
        let state = self.settings_state(index, &action, false);
        c.round_rect(
            r,
            3.0,
            if selected {
                theme.settings_primary_btn
            } else if state.hovered {
                theme.settings_control_hover
            } else {
                theme.settings_control_bg
            },
        );
        c.stroke_round_rect(
            r,
            3.0,
            if state.focused { 1.5 } else { 1.0 },
            if selected || state.focused {
                theme.accent
            } else {
                theme.settings_control_border
            },
        );
        centered(
            c,
            title,
            r,
            11.0,
            if selected {
                theme.settings_primary_text
            } else {
                theme.ink
            },
        );
        self.settings_hit(index, r, action);
    }

    pub(super) fn draw_batch_modal(
        &mut self,
        c: &mut Canvas,
        index: usize,
        width: f32,
        height: f32,
    ) -> Result<()> {
        let Some(modal) = self.settings_ui.batch_rule.clone() else {
            return Ok(());
        };
        let theme = self.theme();
        let layout = BatchModalLayout::new(width, height);
        let r = layout.panel;
        c.fill_rect(rect(0.0, 0.0, width, height), [0.0, 0.0, 0.0, 0.32]);
        c.round_rect(
            rect(r.left - 4.0, r.top + 5.0, r.right + 4.0, r.bottom + 8.0),
            14.0,
            [0.0, 0.0, 0.0, 0.12],
        );
        card(c, &theme, r);
        label(
            c,
            if modal.id.is_some() {
                "编辑批量待办"
            } else {
                "新增批量待办"
            },
            rect(r.left + 24.0, layout.y(9.0), r.right - 60.0, layout.y(39.0)),
            20.0,
            FontWeight::SemiBold,
            theme.ink,
        );
        self.settings_button(
            c,
            index,
            rect(
                r.right - 54.0,
                layout.y(8.0),
                r.right - 22.0,
                layout.y(40.0),
            ),
            SettingsButton {
                label: "",
                icon: Some(Glyph::Close),
                kind: ButtonKind::Ghost,
            },
            SettingsAction::CancelBatchRule,
            false,
        );
        label(
            c,
            "待办内容",
            rect(
                layout.content.left + 2.0,
                layout.y(40.0),
                layout.content.right,
                layout.y(60.0),
            ),
            12.0,
            FontWeight::Medium,
            theme.muted,
        );
        self.batch_input_frame(c, index, layout.content, BATCH_CONTENT_EDIT);
        self.calendar_segment(
            c,
            index,
            layout.segment,
            &["多日期", "每周", "每月"],
            modal.kind as usize,
            SettingsAction::BatchKind,
        );
        match modal.kind {
            0 => self.draw_batch_date_grid(c, index, layout.body, &modal)?,
            1 => {
                label(
                    c,
                    "选择每周重复的日期（可多选）",
                    rect(
                        layout.body.left + 2.0,
                        layout.body.top + 2.0 * layout.scale,
                        layout.body.right,
                        layout.body.top + 26.0 * layout.scale,
                    ),
                    12.0,
                    FontWeight::Medium,
                    theme.muted,
                );
                let cell_w = layout.body.width() / 7.0;
                for day in 1..=7_u8 {
                    let left = layout.body.left + (day - 1) as f32 * cell_w;
                    self.calendar_choice(
                        c,
                        index,
                        rect(
                            left,
                            layout.body.top + 34.0 * layout.scale,
                            left + cell_w - 5.0,
                            layout.body.top + 65.0 * layout.scale,
                        ),
                        &format!("周{}", weekday_label(day)),
                        modal.weekdays.contains(&day),
                        SettingsAction::BatchWeekday(day),
                        false,
                    );
                }
                wrapped(
                    c,
                    "在起止日期范围内，每个选中的星期各生成一条待办。修改规则仅重建未完成项，已完成记录不变。",
                    rect(
                        layout.body.left + 2.0,
                        layout.body.top + 78.0 * layout.scale,
                        layout.body.right - 2.0,
                        layout.body.bottom - 5.0,
                    ),
                    12.0,
                    theme.muted,
                );
            }
            _ => {
                label(
                    c,
                    "选择每月日期；当月不存在的日期会自动跳过",
                    rect(
                        layout.body.left + 2.0,
                        layout.body.top,
                        layout.body.right,
                        layout.body.top + 22.0 * layout.scale,
                    ),
                    11.0,
                    FontWeight::Regular,
                    theme.muted,
                );
                for day in 1..=31_u8 {
                    self.batch_grid_choice(
                        c,
                        index,
                        batch_monthday_rect(layout.body, day),
                        &day.to_string(),
                        modal.monthdays.contains(&day),
                        SettingsAction::BatchMonthday(day),
                    );
                }
            }
        }
        if modal.kind != 0 {
            label(
                c,
                "开始日期",
                rect(
                    layout.start.left + 2.0,
                    layout.y(292.0),
                    layout.start.right,
                    layout.y(312.0),
                ),
                11.0,
                FontWeight::Medium,
                theme.muted,
            );
            label(
                c,
                "结束日期（含当天）",
                rect(
                    layout.end.left + 2.0,
                    layout.y(292.0),
                    layout.end.right,
                    layout.y(312.0),
                ),
                11.0,
                FontWeight::Medium,
                theme.muted,
            );
            self.batch_input_frame(c, index, layout.start, BATCH_START_EDIT);
            self.batch_input_frame(c, index, layout.end, BATCH_END_EDIT);
        } else {
            let range = match (modal.dates.first(), modal.dates.last()) {
                (Some(start), Some(end)) => format!(
                    "已选 {} 天 · {} 至 {}（可跨月选择）",
                    modal.dates.len(),
                    start,
                    end
                ),
                _ => "点击日期多选，可切换月份继续选择".to_owned(),
            };
            label(
                c,
                &range,
                rect(
                    layout.start.left + 2.0,
                    layout.y(302.0),
                    layout.end.right,
                    layout.y(342.0),
                ),
                11.0,
                FontWeight::Regular,
                theme.muted,
            );
        }
        let values = modal.values();
        let (summary, invalid) = if !modal.error.is_empty() {
            (modal.error.clone(), true)
        } else {
            match &values {
                Ok((_, _, _, count)) => (format!("将生成 {count} 条待办（最多 730 条）"), false),
                Err(error) => (error.to_string(), true),
            }
        };
        label(
            c,
            &summary,
            layout.status,
            11.0,
            FontWeight::Regular,
            if invalid {
                theme.settings_danger
            } else {
                theme.muted
            },
        );
        divider(
            c,
            &theme,
            layout.content.left,
            layout.save.top - 6.0,
            layout.content.right,
        );
        self.calendar_choice(
            c,
            index,
            layout.cancel,
            "取消",
            false,
            SettingsAction::CancelBatchRule,
            false,
        );
        self.settings_button(
            c,
            index,
            layout.save,
            SettingsButton {
                label: "保存",
                icon: None,
                kind: ButtonKind::Primary,
            },
            SettingsAction::SaveBatchRule,
            !modal.valid_content() || values.is_err(),
        );
        Ok(())
    }

    fn draw_batch_date_grid(
        &mut self,
        c: &mut Canvas,
        index: usize,
        r: R,
        modal: &BatchTodoModal,
    ) -> Result<()> {
        let theme = self.theme();
        let scale = r.height() / 150.0;
        self.calendar_choice(
            c,
            index,
            rect(r.left, r.top, r.left + 30.0, r.top + 22.0 * scale),
            "‹",
            false,
            SettingsAction::BatchMonth(-1),
            modal.year == 1901 && modal.month == 1,
        );
        self.calendar_choice(
            c,
            index,
            rect(r.right - 30.0, r.top, r.right, r.top + 22.0 * scale),
            "›",
            false,
            SettingsAction::BatchMonth(1),
            modal.year == 2100 && modal.month == 12,
        );
        centered(
            c,
            &format!("{} 年 {} 月", modal.year, modal.month),
            rect(r.left + 40.0, r.top, r.right - 40.0, r.top + 22.0 * scale),
            13.0,
            theme.ink,
        );
        let cell_w = r.width() / 7.0;
        let headers = weekday_headers(self.config.week_starts_monday);
        for (column, title) in headers.iter().enumerate() {
            centered(
                c,
                title,
                rect(
                    r.left + column as f32 * cell_w,
                    r.top + 23.0 * scale,
                    r.left + (column + 1) as f32 * cell_w,
                    r.top + 39.0 * scale,
                ),
                10.0,
                theme.muted,
            );
        }
        for (position, date) in
            CalendarService::month_grid(modal.year, modal.month, self.config.week_starts_monday)?
                .into_iter()
                .enumerate()
        {
            let bounds = batch_date_cell_rect(r, position);
            if date.month() == modal.month && date.year() == modal.year {
                self.batch_grid_choice(
                    c,
                    index,
                    bounds,
                    &date.day().to_string(),
                    modal.dates.contains(&date),
                    SettingsAction::BatchDate(date),
                );
            } else {
                centered(c, &date.day().to_string(), bounds, 10.0, theme.dimmed);
            }
        }
        Ok(())
    }

    pub(super) fn batch_settings_edit(&mut self, id: u32, notification: u32) -> Result<()> {
        if notification == EDIT_CANCEL {
            return self.settings_action(SettingsAction::CancelBatchRule);
        }
        if let Some(edit) = self.controls.get(&id)
            && let Some(modal) = self.settings_ui.batch_rule.as_mut()
        {
            let value = text(*edit);
            match id {
                BATCH_CONTENT_EDIT => modal.content = value,
                BATCH_START_EDIT => modal.start_date = value,
                BATCH_END_EDIT => modal.end_date = value,
                _ => {}
            }
            modal.error.clear();
        }
        if notification == EDIT_COMMIT {
            return self.settings_action(SettingsAction::SaveBatchRule);
        }
        if notification == EN_CHANGE || notification == EN_KILLFOCUS {
            self.invalidate_settings();
        }
        Ok(())
    }
}

fn batch_date_cell_rect(body: R, position: usize) -> R {
    let scale = body.height() / 150.0;
    let cell_w = body.width() / 7.0;
    let left = body.left + (position % 7) as f32 * cell_w;
    let top = body.top + (40.0 + (position / 7) as f32 * 18.0) * scale;
    rect(left + 1.0, top, left + cell_w - 3.0, top + 17.0 * scale)
}

fn batch_monthday_rect(body: R, day: u8) -> R {
    let scale = body.height() / 150.0;
    let position = day.saturating_sub(1) as usize;
    let cell_w = body.width() / 7.0;
    let left = body.left + (position % 7) as f32 * cell_w;
    let top = body.top + (25.0 + (position / 7) as f32 * 25.0) * scale;
    rect(left, top, left + cell_w - 5.0, top + 21.0 * scale)
}

fn inset_edit(r: R) -> R {
    let vertical = ((r.height() - 22.0) / 2.0).clamp(1.0, 6.0);
    rect(
        r.left + 8.0,
        r.top + vertical,
        r.right - 8.0,
        r.bottom - vertical,
    )
}

fn parse_batch_date(value: &str) -> Result<NaiveDate> {
    let value = value.trim();
    let date =
        NaiveDate::parse_from_str(value, "%Y-%m-%d").context("日期请使用 YYYY-MM-DD 格式")?;
    if date.to_string() != value || !(1901..=2100).contains(&date.year()) {
        return Err(anyhow!("日期请使用 YYYY-MM-DD，支持 1901 至 2100 年"));
    }
    Ok(date)
}

impl App {
    fn schedule_batch_action(&mut self, action: &SettingsAction) -> Result<bool> {
        match action {
            SettingsAction::ScheduleMode(option) => {
                let previous = self.config.schedule.clone();
                self.config.schedule.mode = match option {
                    1 => WorkScheduleMode::SingleSunday,
                    2 => WorkScheduleMode::BigSmallWeek,
                    3 => WorkScheduleMode::CustomMonthly,
                    _ => WorkScheduleMode::DoubleWeekend,
                };
                self.save_schedule_change(previous)?;
            }
            SettingsAction::ScheduleRestWeekday(day) => {
                if !(1..=7).contains(day) {
                    return Ok(true);
                }
                let previous = self.config.schedule.clone();
                self.config.schedule.rest_weekday = *day;
                if self.config.schedule.alt_weekday == *day {
                    self.config.schedule.alt_weekday = if *day == 6 { 7 } else { 6 };
                }
                self.save_schedule_change(previous)?;
            }
            SettingsAction::ScheduleAltWeekday(day) => {
                if !(1..=7).contains(day) || *day == self.config.schedule.rest_weekday {
                    return Ok(true);
                }
                let previous = self.config.schedule.clone();
                self.config.schedule.alt_weekday = *day;
                self.save_schedule_change(previous)?;
            }
            SettingsAction::ScheduleAnchor(is_off) => {
                let previous = self.config.schedule.clone();
                let today = Local::now().date_naive();
                let monday =
                    today - chrono::Duration::days(today.weekday().num_days_from_monday() as i64);
                let anchor = monday
                    + chrono::Duration::days(
                        self.config.schedule.alt_weekday.saturating_sub(1) as i64
                    );
                self.config.schedule.anchor_date = anchor.to_string();
                self.config.schedule.anchor_is_off = *is_off;
                self.save_schedule_change(previous)?;
            }
            SettingsAction::ScheduleMonth(delta) => {
                let (year, month) = shifted_settings_month(
                    self.settings_ui.schedule_year,
                    self.settings_ui.schedule_month,
                    *delta,
                );
                self.settings_ui.schedule_year = year;
                self.settings_ui.schedule_month = month;
            }
            SettingsAction::ScheduleOverride(date) => {
                let current = self
                    .store
                    .schedule_overrides_in_range(*date, *date)?
                    .get(date)
                    .copied();
                self.store
                    .set_schedule_override(*date, next_schedule_override(current))?;
                self.status = format!("已更新 {} 的工作安排", date);
                self.invalidate();
            }
            SettingsAction::ClearScheduleMonth => {
                self.store.clear_month_schedule_overrides(
                    self.settings_ui.schedule_year,
                    self.settings_ui.schedule_month,
                )?;
                self.status = "已清除本月手动排班，恢复工作制与官方安排".to_owned();
                self.invalidate();
            }
            SettingsAction::NewBatchRule => {
                self.save_settings_edits()?;
                self.settings_ui.batch_delete_confirm = None;
                self.settings_ui.scale_open = false;
                self.settings_ui.batch_rule = Some(BatchTodoModal::new(Local::now().date_naive()));
                self.build_settings()?;
                self.focus_batch_content();
            }
            SettingsAction::EditBatchRule(id) => {
                self.save_settings_edits()?;
                if let Some(rule) = self
                    .store
                    .batch_todo_rules()?
                    .into_iter()
                    .find(|rule| rule.id == *id)
                {
                    self.settings_ui.batch_delete_confirm = None;
                    self.settings_ui.batch_rule = Some(BatchTodoModal::from_rule(rule));
                    self.build_settings()?;
                    self.focus_batch_content();
                }
            }
            SettingsAction::BatchKind(kind) => {
                self.capture_batch_edits();
                if let Some(modal) = self.settings_ui.batch_rule.as_mut() {
                    modal.kind = (*kind).min(2);
                    modal.error.clear();
                }
            }
            SettingsAction::BatchMonth(delta) => {
                if let Some(modal) = self.settings_ui.batch_rule.as_mut() {
                    (modal.year, modal.month) =
                        shifted_settings_month(modal.year, modal.month, *delta);
                }
            }
            SettingsAction::BatchDate(date) => {
                if let Some(modal) = self.settings_ui.batch_rule.as_mut() {
                    toggle_batch_value(&mut modal.dates, *date);
                    modal.error.clear();
                }
            }
            SettingsAction::BatchWeekday(day) => {
                if (1..=7).contains(day)
                    && let Some(modal) = self.settings_ui.batch_rule.as_mut()
                {
                    toggle_batch_value(&mut modal.weekdays, *day);
                    modal.error.clear();
                }
            }
            SettingsAction::BatchMonthday(day) => {
                if (1..=31).contains(day)
                    && let Some(modal) = self.settings_ui.batch_rule.as_mut()
                {
                    toggle_batch_value(&mut modal.monthdays, *day);
                    modal.error.clear();
                }
            }
            SettingsAction::SaveBatchRule => {
                self.capture_batch_edits();
                let Some(modal) = self.settings_ui.batch_rule.clone() else {
                    return Ok(true);
                };
                let result = (|| -> Result<(BatchTodoRule, usize)> {
                    if !modal.valid_content() {
                        return Err(anyhow!("请输入待办内容，且不超过 65536 字节"));
                    }
                    let (kind, start, end, _) = modal.values()?;
                    self.store.save_batch_todo_rule(
                        modal.id,
                        modal.content.trim(),
                        &kind,
                        start,
                        end,
                    )
                })();
                match result {
                    Ok((_, count)) => {
                        self.settings_ui.batch_rule = None;
                        self.status =
                            format!("批量规则已保存，生成 {count} 条待办；已完成记录保留");
                        self.reload_batch_todos()?;
                        self.build_settings()?;
                        self.focus_settings_window();
                    }
                    Err(error) => {
                        if let Some(modal) = self.settings_ui.batch_rule.as_mut() {
                            modal.error = error.to_string();
                        }
                    }
                }
            }
            SettingsAction::CancelBatchRule => {
                self.settings_ui.batch_rule = None;
                self.build_settings()?;
                self.focus_settings_window();
            }
            SettingsAction::DeleteBatchConfirm(id) => {
                self.settings_ui.batch_delete_confirm = Some(*id);
            }
            SettingsAction::CancelBatchDelete => {
                self.settings_ui.batch_delete_confirm = None;
            }
            SettingsAction::DeleteBatchRule(id, delete_unfinished) => {
                self.store.delete_batch_todo_rule(*id, *delete_unfinished)?;
                self.settings_ui.batch_delete_confirm = None;
                self.status = if *delete_unfinished {
                    "规则及其未完成待办已移除，已完成记录保留"
                } else {
                    "规则已删除，已有待办全部保留"
                }
                .to_owned();
                self.reload_batch_todos()?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn save_schedule_change(&mut self, previous: WorkScheduleConfig) -> Result<()> {
        if let Err(error) = self.config.save(&self.paths) {
            self.config.schedule = previous;
            return Err(error);
        }
        self.status = "工作与休息安排已保存".to_owned();
        self.invalidate();
        Ok(())
    }

    fn capture_batch_edits(&mut self) {
        for id in [BATCH_CONTENT_EDIT, BATCH_START_EDIT, BATCH_END_EDIT] {
            if let Some(edit) = self.controls.get(&id)
                && let Some(modal) = self.settings_ui.batch_rule.as_mut()
            {
                let value = text(*edit);
                match id {
                    BATCH_CONTENT_EDIT => modal.content = value,
                    BATCH_START_EDIT => modal.start_date = value,
                    BATCH_END_EDIT => modal.end_date = value,
                    _ => {}
                }
            }
        }
    }

    fn focus_batch_content(&self) {
        if let Some(edit) = self.controls.get(&BATCH_CONTENT_EDIT) {
            unsafe {
                let _ = SetFocus(Some(*edit));
            }
        }
    }

    fn reload_batch_todos(&mut self) -> Result<()> {
        // Never rebuild the note editor here: its unsaved text/IME composition is independent.
        if let Some(date) = self.memo_date {
            self.memo_todos = self.store.day(date)?.todos;
        }
        self.invalidate();
        Ok(())
    }
}

fn next_schedule_override(current: Option<bool>) -> Option<bool> {
    match current {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    }
}

fn shifted_settings_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let value = (year * 12 + month as i32 - 1 + delta).clamp(1901 * 12, 2100 * 12 + 11);
    (value.div_euclid(12), value.rem_euclid(12) as u32 + 1)
}

fn toggle_batch_value<T: Ord>(values: &mut BTreeSet<T>, value: T) {
    if !values.remove(&value) {
        values.insert(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(value: &str) -> NaiveDate {
        parse_batch_date(value).unwrap()
    }

    #[test]
    fn dates_are_exact_and_selection_is_ordered_across_months() {
        assert_eq!(parse_batch_date(" 2024-02-29 ").unwrap().day(), 29);
        for value in ["2024-2-9", "2023-02-29", "2101-01-01", "2024/02/29", ""] {
            assert!(parse_batch_date(value).is_err(), "{value}");
        }
        let mut modal = BatchTodoModal::new(date("2024-02-29"));
        toggle_batch_value(&mut modal.dates, date("2024-03-01"));
        toggle_batch_value(&mut modal.dates, date("2024-02-28"));
        let (kind, start, end, count) = modal.values().unwrap();
        assert_eq!(
            (start, end, count),
            (date("2024-02-28"), date("2024-03-01"), 3)
        );
        assert_eq!(
            kind,
            BatchRuleKind::Dates(vec![start, date("2024-02-29"), end])
        );
        toggle_batch_value(&mut modal.dates, date("2024-02-29"));
        assert_eq!(modal.values().unwrap().3, 2);
    }

    #[test]
    fn weekly_monthly_values_and_ranges_are_validated_without_losing_choices() {
        let mut modal = BatchTodoModal::new(date("2024-01-01"));
        modal.start_date = "2024-02-01".to_owned();
        modal.end_date = "2024-03-31".to_owned();
        modal.weekdays = [1, 7].into_iter().collect();
        modal.monthdays = [29, 31].into_iter().collect();
        modal.kind = 1;
        assert_eq!(modal.values().unwrap().0, BatchRuleKind::Weekly(vec![1, 7]));
        modal.kind = 2;
        assert_eq!(modal.values().unwrap().3, 3);
        assert_eq!(modal.weekdays, [1, 7].into_iter().collect());
        modal.end_date = "2024-01-31".to_owned();
        assert!(modal.values().is_err());
        modal.kind = 0;
        assert_eq!(modal.values().unwrap().3, 1);
        modal.dates.clear();
        assert!(modal.values().is_err());
    }

    #[test]
    fn modal_fields_and_all_kind_grids_fit_minimum_settings_client() {
        for (width, height) in [(704.0, 460.0), (720.0, 500.0), (704.0, 400.0)] {
            let layout = BatchModalLayout::new(width, height);
            assert!(layout.panel.left >= 0.0 && layout.panel.right <= width);
            assert!(layout.panel.top >= 0.0 && layout.panel.bottom <= height);
            assert!(layout.content.bottom < layout.segment.top);
            assert!(layout.segment.bottom < layout.body.top);
            assert!(layout.body.bottom < layout.start.top);
            assert!(layout.start.bottom < layout.status.top);
            assert!(layout.status.bottom < layout.save.top - 6.0);
            assert_eq!(layout.save.bottom, layout.panel.bottom - 14.0);
            assert_eq!(layout.cancel.top, layout.save.top);
            assert!(layout.start.right < layout.end.left);
            for frame in [layout.content, layout.start, layout.end] {
                let edit = inset_edit(frame);
                assert!(edit.height() >= 21.9 && edit.left > frame.left);
                assert!(edit.top >= frame.top && edit.bottom <= frame.bottom);
            }
            // Multi-date mode always has six rows, monthly mode has five.
            for position in 0..42 {
                let cell = batch_date_cell_rect(layout.body, position);
                assert!(cell.top >= layout.body.top && cell.bottom <= layout.body.bottom);
                assert!(cell.left >= layout.body.left && cell.right <= layout.body.right);
            }
            for day in 1..=31 {
                let cell = batch_monthday_rect(layout.body, day);
                assert!(cell.top >= layout.body.top && cell.bottom <= layout.body.bottom);
                assert!(cell.left >= layout.body.left && cell.right <= layout.body.right);
            }
            // Weekly choices and the explanatory text sit inside the same body.
            assert!(layout.body.top + 65.0 * layout.scale < layout.body.bottom - 5.0);
        }
    }

    #[test]
    fn calendar_cards_and_native_label_edit_positions_share_layout() {
        for mode in [
            WorkScheduleMode::DoubleWeekend,
            WorkScheduleMode::SingleSunday,
            WorkScheduleMode::BigSmallWeek,
            WorkScheduleMode::CustomMonthly,
        ] {
            let layout = CalendarSettingsLayout::new(248.0, 112.0, 688.0, mode, 3, true);
            assert!(layout.options.bottom < layout.schedule.top);
            assert!(layout.schedule.bottom < layout.holidays.top);
            assert!(layout.holidays.bottom < layout.colors.top);
            assert!(layout.colors.bottom < layout.batch.top);
            assert_eq!(layout.batch.bottom - 112.0 + 16.0, layout.content_height);
            for position in 0..8 {
                let input = layout.color_input(position);
                let edit = inset_edit(input);
                assert!(input.top > layout.colors.top && input.bottom < layout.colors.bottom);
                assert!(edit.left > input.left && edit.right < input.right);
                assert!(input.left > layout.colors.left && input.right < layout.colors.right);
            }
        }
    }

    #[test]
    fn month_limits_and_manual_schedule_cycle_are_stable() {
        assert_eq!(shifted_settings_month(2024, 1, -1), (2023, 12));
        assert_eq!(shifted_settings_month(1901, 1, -1), (1901, 1));
        assert_eq!(shifted_settings_month(2100, 12, 1), (2100, 12));
        assert_eq!(next_schedule_override(None), Some(true));
        assert_eq!(next_schedule_override(Some(true)), Some(false));
        assert_eq!(next_schedule_override(Some(false)), None);
    }
}
