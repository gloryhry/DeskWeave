use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubLabel {
    Festival,
    SolarTerm,
    Lunar,
}

fn day_sub_label(day: &CalendarCell) -> (&str, SubLabel) {
    if !day.festival.is_empty() {
        (&day.festival, SubLabel::Festival)
    } else if !day.solar_term.is_empty() {
        (&day.solar_term, SubLabel::SolarTerm)
    } else {
        (&day.lunar, SubLabel::Lunar)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DayIndicator {
    TodoPending,
    TodoDone,
    Note,
}

fn day_indicators(day: &CalendarCell) -> Vec<DayIndicator> {
    let mut indicators = Vec::with_capacity(2);
    if day.unfinished_todos > 0 {
        indicators.push(DayIndicator::TodoPending);
    } else if day.completed_todos > 0 {
        indicators.push(DayIndicator::TodoDone);
    }
    if day.has_notes {
        indicators.push(DayIndicator::Note);
    }
    indicators
}

impl App {
    pub(super) fn draw_calendar(&mut self, c: &mut Canvas, i: usize, w: f32, h: f32) -> Result<()> {
        let theme = self.theme();
        self.draw_frosted(c, self.panes[i].hwnd, w, h);
        let pad = 26.0_f32.min((w / 8.0).max(12.0));
        let left = pad;
        let right = (w - pad).max(left + 1.0);
        let compact = w < 380.0;
        let narrow = w < 320.0;
        let top = 23.0;
        let today = Local::now().date_naive();
        let current = self.year == today.year() && (self.year_view || self.month == today.month());
        let title = if self.year_view {
            format!("{}年", self.year)
        } else {
            format!("{}年 {}月", self.year, self.month)
        };
        let switch_w = 72.0_f32.min((right - left) * 0.40);
        let switch_y = if compact { top + 36.0 } else { top };
        let switch_r = rect(right - switch_w, switch_y, right, switch_y + 28.0);
        let nav_right = if compact { right } else { switch_r.left - 10.0 };
        let nav_left = nav_right - 64.0;
        let title_right = if !compact && !current {
            nav_left - 60.0
        } else {
            nav_left - 8.0
        };
        let title_r = rect(left, top - 1.0, title_right.max(left + 46.0), top + 28.0);
        let title_state = self.calendar_state(i, &Action::Year);
        if title_state.hovered && !self.year_view {
            c.round_rect(title_r, 6.0, theme.hover_fill);
        }
        c.text_styled(
            &title,
            title_r,
            TextStyle {
                size: if narrow { 17.0 } else { 19.0 },
                weight: FontWeight::SemiBold,
                valign: VAlign::Center,
                ..Default::default()
            },
            theme.ink,
        );
        self.panes[i].hits.push(Hit {
            rect: title_r,
            action: Action::Year,
        });
        for (r, glyph, action) in [
            (
                rect(nav_left, top, nav_left + 28.0, top + 28.0),
                Glyph::ChevronLeft,
                Action::Previous,
            ),
            (
                rect(nav_right - 28.0, top, nav_right, top + 28.0),
                Glyph::ChevronRight,
                Action::Next,
            ),
        ] {
            widgets::draw_button(
                c,
                &theme,
                r,
                "",
                Some(glyph),
                ButtonKind::Ghost,
                self.calendar_state(i, &action),
            );
            self.panes[i].hits.push(Hit { rect: r, action });
        }
        if !current {
            let today_r = if compact {
                rect(left, switch_y, left + 52.0, switch_y + 28.0)
            } else {
                rect(nav_left - 56.0, top, nav_left - 4.0, top + 28.0)
            };
            widgets::draw_button(
                c,
                &theme,
                today_r,
                "今天",
                None,
                ButtonKind::Ghost,
                self.calendar_state(i, &Action::Today),
            );
            self.panes[i].hits.push(Hit {
                rect: today_r,
                action: Action::Today,
            });
        }
        widgets::draw_segmented_switch(
            c,
            &theme,
            switch_r,
            &["月", "年"],
            usize::from(self.year_view),
            WidgetState::default(),
        );
        let middle = (switch_r.left + switch_r.right) / 2.0;
        self.panes[i].hits.push(Hit {
            rect: rect(switch_r.left, switch_r.top, middle, switch_r.bottom),
            action: Action::Month,
        });
        self.panes[i].hits.push(Hit {
            rect: rect(middle, switch_r.top, switch_r.right, switch_r.bottom),
            action: Action::Year,
        });
        let grid_top = if compact { 100.0 } else { 70.0 };
        let viewport = rect(
            left - 3.0,
            grid_top,
            right + 3.0,
            (h - 21.0).max(grid_top + 1.0),
        );
        if self.year_view {
            self.draw_year_grid(c, i, viewport, w, &theme)?;
        } else {
            self.draw_month_grid(
                c, i, self.year, self.month, viewport, false, viewport, &theme,
            )?;
        }
        Ok(())
    }

    fn calendar_state(&self, i: usize, action: &Action) -> WidgetState {
        WidgetState {
            hovered: self.panes[i].hovered.as_ref() == Some(action),
            focused: self.panes[i].focused.as_ref() == Some(action),
            ..Default::default()
        }
    }

    fn draw_year_grid(
        &mut self,
        c: &mut Canvas,
        i: usize,
        viewport: R,
        w: f32,
        theme: &Theme,
    ) -> Result<()> {
        let cols = if w >= 380.0 {
            3_usize
        } else if w >= 250.0 {
            2
        } else {
            1
        };
        let gap = 14.0;
        let tw = ((viewport.right - viewport.left) - gap * (cols - 1) as f32) / cols as f32;
        let month_h = (tw * 1.18 + 50.0).max(156.0);
        let rows = 12_usize.div_ceil(cols);
        let content_h = rows as f32 * (month_h + 14.0) - 14.0;
        self.memo_ui.year_scroll_max = (content_h - (viewport.bottom - viewport.top)).max(0.0);
        self.year_scroll = self.year_scroll.clamp(0.0, self.memo_ui.year_scroll_max);
        c.push_clip(viewport);
        let result = (|| -> Result<()> {
            for month in 1..=12_u32 {
                let n = (month - 1) as usize;
                let x = viewport.left + (n % cols) as f32 * (tw + gap);
                let y = viewport.top + (n / cols) as f32 * (month_h + 14.0) - self.year_scroll;
                if y + month_h < viewport.top || y > viewport.bottom {
                    continue;
                }
                let title_r = rect(x, y, x + tw, y + 25.0);
                let action = Action::JumpMonth(month);
                if self.calendar_state(i, &action).hovered {
                    c.round_rect(title_r, 5.0, theme.hover_fill);
                }
                c.text_styled(
                    &format!("{month}月"),
                    title_r,
                    TextStyle {
                        size: 13.0,
                        weight: FontWeight::SemiBold,
                        valign: VAlign::Center,
                        ..Default::default()
                    },
                    if self.year == Local::now().year() && month == Local::now().month() {
                        theme.accent
                    } else {
                        theme.ink
                    },
                );
                if let Some(hit) = intersection(title_r, viewport) {
                    self.panes[i].hits.push(Hit { rect: hit, action });
                }
                self.draw_month_grid(
                    c,
                    i,
                    self.year,
                    month,
                    rect(x, y + 29.0, x + tw, y + month_h),
                    true,
                    viewport,
                    theme,
                )?;
            }
            Ok(())
        })();
        c.pop_clip();
        result?;
        let opacity = scroll_alpha(self.memo_ui.year_scrollbar_interaction);
        let hovered = contains(viewport, self.panes[i].mouse.0, self.panes[i].mouse.1)
            && self.panes[i].mouse.0 >= viewport.right - 8.0;
        widgets::draw_scrollbar(
            c,
            theme,
            rect(
                viewport.right + 6.0,
                viewport.top,
                viewport.right + 10.0,
                viewport.bottom,
            ),
            content_h,
            self.year_scroll,
            hovered,
            if hovered { 1.0 } else { opacity },
        );
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_month_grid(
        &mut self,
        c: &mut Canvas,
        i: usize,
        year: i32,
        month: u32,
        r: R,
        mini: bool,
        clip: R,
        theme: &Theme,
    ) -> Result<()> {
        let view = CalendarService::month(
            year,
            month,
            Local::now().date_naive(),
            &self.store,
            &self.config,
        )?;
        let cw = (r.right - r.left) / 7.0;
        let header_h = if mini { 19.0 } else { 25.0 };
        let ch = ((r.bottom - r.top - header_h) / 6.0).max(1.0);
        let names = if self.config.week_starts_monday {
            ["一", "二", "三", "四", "五", "六", "日"]
        } else {
            ["日", "一", "二", "三", "四", "五", "六"]
        };
        for (n, name) in names.iter().enumerate() {
            let x = r.left + n as f32 * cw;
            let weekend = matches!(*name, "六" | "日");
            c.text_styled(
                name,
                rect(x, r.top, x + cw, r.top + header_h),
                TextStyle {
                    size: if mini { 9.0 } else { 11.0 },
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                if weekend {
                    theme.weekend_text
                } else {
                    theme.muted
                },
            );
        }
        for (n, day) in view.cells.iter().enumerate() {
            if mini && !day.in_month {
                continue;
            }
            let x = r.left + (n % 7) as f32 * cw;
            let y = r.top + header_h + (n / 7) as f32 * ch;
            let cell = rect(x + 1.0, y + 1.0, x + cw - 1.0, y + ch - 1.0);
            if intersection(cell, clip).is_none() {
                continue;
            }
            let action = Action::Date(day.date);
            let hovered = self.calendar_state(i, &action).hovered;
            let selected = self.memo_date == Some(day.date);
            let radius = if mini { 4.0 } else { 8.0 };
            if hovered {
                c.round_rect(cell, radius, theme.hover_fill);
            }
            if let Some(badge) = day.badge {
                c.round_rect(
                    cell,
                    radius,
                    if badge == DayBadgeKind::Off {
                        theme.holiday_off_bg
                    } else {
                        theme.holiday_work_bg
                    },
                );
            }
            let cx = x + cw / 2.0;
            let number_h = if mini { ch.min(20.0) } else { ch.min(29.0) };
            let number_y = if mini {
                y + (ch - number_h) / 2.0
            } else {
                y + 1.0
            };
            let cy = number_y + number_h / 2.0;
            let circle_r = if mini {
                (cw.min(ch) / 2.0 - 1.5).clamp(4.0, 11.0)
            } else {
                (cw / 2.0 - 5.0).clamp(10.0, 15.0)
            };
            if let Some(value) = &day.color {
                c.fill_circle(
                    cx,
                    cy,
                    circle_r,
                    alpha(hex(value), if theme.is_dark { 0.28 } else { 0.17 }),
                );
            }
            if day.is_today {
                c.fill_circle(cx, cy, circle_r, theme.today_fill);
                if let Some(value) = &day.color {
                    c.stroke_circle(cx, cy, circle_r + 1.5, 1.5, hex(value));
                }
            }
            if selected {
                c.stroke_round_rect(
                    cell,
                    radius,
                    if mini { 1.0 } else { 1.4 },
                    theme.selected_border,
                );
            }
            let weekend = day.is_rest_day;
            let ink = if day.is_today {
                theme.today_text
            } else if !day.in_month {
                theme.dimmed
            } else if weekend {
                theme.weekend_text
            } else {
                theme.ink
            };
            c.text_styled(
                &day.date.day().to_string(),
                rect(x, number_y, x + cw, number_y + number_h),
                TextStyle {
                    size: if mini {
                        if cw < 18.0 { 11.5 } else { 12.5 }
                    } else if cw < 36.0 {
                        15.0
                    } else {
                        17.0
                    },
                    weight: if day.is_today {
                        FontWeight::SemiBold
                    } else {
                        FontWeight::Regular
                    },
                    align: TextAlign::Center,
                    valign: VAlign::Center,
                    ..Default::default()
                },
                ink,
            );
            if !mini {
                let (sub, kind) = day_sub_label(day);
                let lunar_y = (y + ch - 22.5).max(number_y + number_h - 1.5);
                c.text_styled(
                    sub,
                    rect(x, lunar_y, x + cw, y + ch - 8.5),
                    TextStyle {
                        size: if cw < 38.0 { 9.0 } else { 10.0 },
                        align: TextAlign::Center,
                        valign: VAlign::Center,
                        ..Default::default()
                    },
                    if !day.in_month {
                        alpha(theme.dimmed, 0.68)
                    } else {
                        match kind {
                            SubLabel::Festival => theme.weekend_text,
                            SubLabel::SolarTerm => theme.accent,
                            SubLabel::Lunar => theme.muted,
                        }
                    },
                );
            }
            if let Some(kind) = day.badge {
                let badge = if kind == DayBadgeKind::Off {
                    theme.holiday_off_badge
                } else {
                    theme.holiday_work_badge
                };
                if mini {
                    c.fill_circle(cell.right - 2.5, cell.top + 2.8, 2.5, badge);
                } else {
                    let badge_size = if cw < 38.0 { 11.0 } else { 13.0 };
                    let badge_r = rect(
                        cell.right - badge_size,
                        cell.top + 1.0,
                        cell.right,
                        cell.top + 1.0 + badge_size,
                    );
                    c.round_rect(badge_r, 3.0, badge);
                    c.text_styled(
                        if kind == DayBadgeKind::Off {
                            "休"
                        } else {
                            "班"
                        },
                        badge_r,
                        TextStyle {
                            size: 8.0,
                            align: TextAlign::Center,
                            valign: VAlign::Center,
                            ..Default::default()
                        },
                        theme.badge_text,
                    );
                }
            }
            let indicators = day_indicators(day);
            let dots = indicators.len();
            let (dot_y, dot_radius, spacing) = if mini {
                (y + ch - 2.4, 1.7, 4.8)
            } else {
                (y + ch - 4.2, 2.3, 7.0)
            };
            for (dot, indicator) in indicators.into_iter().enumerate() {
                let dot_ink = match indicator {
                    DayIndicator::TodoPending => theme.todo_pending_dot,
                    DayIndicator::TodoDone => theme.todo_done_dot,
                    DayIndicator::Note => theme.note_dot,
                };
                let dx = cx + (dot as f32 - (dots as f32 - 1.0) / 2.0) * spacing;
                c.fill_circle(dx, dot_y, dot_radius, dot_ink);
            }
            if let Some(hit) = intersection(cell, clip) {
                self.panes[i].hits.push(Hit { rect: hit, action });
            }
        }
        Ok(())
    }

    pub(super) fn calendar_action(&mut self, action: Action) -> Result<bool> {
        match action {
            Action::Previous | Action::Next => {
                let step = if action == Action::Previous { -1 } else { 1 };
                if self.year_view {
                    self.year = (self.year + step).clamp(1901, 2100);
                } else {
                    let index = (self.year * 12 + self.month as i32 - 1 + step)
                        .clamp(1901 * 12, 2100 * 12 + 11);
                    self.year = index / 12;
                    self.month = (index % 12 + 1) as u32;
                }
                self.year_scroll = 0.0;
                self.sync_year();
            }
            Action::Today => {
                let today = Local::now().date_naive();
                self.year = today.year().clamp(1901, 2100);
                self.month = today.month();
                self.year_scroll = 0.0;
                self.sync_year();
            }
            Action::Month => {
                self.year_view = false;
            }
            Action::Year => {
                self.year_view = true;
            }
            Action::JumpMonth(month) => {
                self.month = month.clamp(1, 12);
                self.year_view = false;
            }
            Action::Date(date) => {
                self.open_memo(if self.memo_date == Some(date) {
                    None
                } else {
                    Some(date)
                })?;
            }
            _ => return Ok(false),
        }
        self.update_calendar_layout()?;
        if let Some(hwnd) = self.window(CAL) {
            self.invalidate_hwnd(hwnd);
        }
        Ok(true)
    }

    pub(super) fn calendar_wheel(&mut self, delta: f32) -> Result<()> {
        if !delta.is_finite() {
            return Ok(());
        }
        if self.year_view {
            self.year_scroll =
                (self.year_scroll - delta / 120.0 * 56.0).clamp(0.0, self.memo_ui.year_scroll_max);
            self.memo_ui.year_scrollbar_interaction = Some(Instant::now());
            self.ensure_ui_timer();
            if let Some(hwnd) = self.window(CAL) {
                self.invalidate_hwnd(hwnd);
            }
        } else {
            self.memo_ui.month_wheel_remainder += delta;
            while self.memo_ui.month_wheel_remainder.abs() >= 120.0 {
                let previous = self.memo_ui.month_wheel_remainder > 0.0;
                self.memo_ui.month_wheel_remainder -= if previous { 120.0 } else { -120.0 };
                self.calendar_action(if previous {
                    Action::Previous
                } else {
                    Action::Next
                })?;
            }
        }
        Ok(())
    }
}

fn intersection(a: R, b: R) -> Option<R> {
    let r = rect(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    );
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

pub(super) fn scroll_alpha(since: Option<Instant>) -> f32 {
    since
        .map(|time| {
            let elapsed = time.elapsed().as_secs_f32();
            if elapsed < 1.0 {
                1.0
            } else {
                (1.0 - (elapsed - 1.0) / 0.25).clamp(0.0, 1.0)
            }
        })
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> CalendarCell {
        CalendarCell {
            date: NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            in_month: true,
            is_today: false,
            lunar: String::new(),
            solar_term: String::new(),
            festival: String::new(),
            holiday: None,
            is_rest_day: false,
            badge: None,
            schedule_override: None,
            color: None,
            has_notes: false,
            unfinished_todos: 0,
            completed_todos: 0,
        }
    }

    #[test]
    fn sub_label_prefers_festival_then_term_then_lunar() {
        let mut day = day();
        day.lunar = "十五".into();
        assert_eq!(day_sub_label(&day), ("十五", SubLabel::Lunar));
        day.solar_term = "清明".into();
        assert_eq!(day_sub_label(&day), ("清明", SubLabel::SolarTerm));
        day.festival = "清明节".into();
        assert_eq!(day_sub_label(&day), ("清明节", SubLabel::Festival));
    }

    #[test]
    fn indicators_distinguish_pending_completed_and_empty_days() {
        let mut day = day();
        assert!(day_indicators(&day).is_empty());
        day.unfinished_todos = 1;
        assert_eq!(day_indicators(&day), [DayIndicator::TodoPending]);
        day.completed_todos = 2;
        assert_eq!(day_indicators(&day), [DayIndicator::TodoPending]);
        day.unfinished_todos = 0;
        assert_eq!(day_indicators(&day), [DayIndicator::TodoDone]);
        day.completed_todos = 0;
        assert!(day_indicators(&day).is_empty());
    }

    #[test]
    fn note_indicator_stays_independent_of_todo_status_and_date_color() {
        let mut day = day();
        day.color = Some("#FC4A46".into());
        assert!(day_indicators(&day).is_empty());
        day.has_notes = true;
        assert_eq!(day_indicators(&day), [DayIndicator::Note]);
        day.unfinished_todos = 1;
        assert_eq!(
            day_indicators(&day),
            [DayIndicator::TodoPending, DayIndicator::Note]
        );
        day.unfinished_todos = 0;
        day.completed_todos = 1;
        assert_eq!(
            day_indicators(&day),
            [DayIndicator::TodoDone, DayIndicator::Note]
        );
        day.color = None;
        assert_eq!(
            day_indicators(&day),
            [DayIndicator::TodoDone, DayIndicator::Note]
        );
    }
}
