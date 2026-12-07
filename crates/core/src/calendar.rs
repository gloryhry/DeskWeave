use crate::{AppConfig, HolidayDay, Store, WorkScheduleConfig, WorkScheduleMode};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Duration, NaiveDate};
use lunar_rust::{
    lunar::LunarRefHelper,
    solar::{self, SolarRefHelper},
};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DayBadgeKind {
    Off,
    Work,
}

/// Resolve civil rest/work status. Manual decisions outrank official notices, then local rules.
pub fn resolve_day_schedule(
    date: NaiveDate,
    holiday: Option<&HolidayDay>,
    manual_override: Option<bool>,
    schedule: &WorkScheduleConfig,
) -> (bool, Option<DayBadgeKind>) {
    let badge = |is_off| {
        Some(if is_off {
            DayBadgeKind::Off
        } else {
            DayBadgeKind::Work
        })
    };
    if let Some(is_off) = manual_override {
        return (is_off, badge(is_off));
    }
    if let Some(holiday) = holiday {
        return (holiday.is_off_day, badge(holiday.is_off_day));
    }
    let weekday = date.weekday().number_from_monday() as u8;
    let weekend = weekday >= 6;
    match schedule.mode {
        WorkScheduleMode::DoubleWeekend | WorkScheduleMode::CustomMonthly => (weekend, None),
        WorkScheduleMode::SingleSunday => {
            let is_off = weekday == schedule.rest_weekday;
            (
                is_off,
                if weekend && !is_off {
                    badge(false)
                } else {
                    None
                },
            )
        }
        WorkScheduleMode::BigSmallWeek => {
            if weekday == schedule.rest_weekday {
                return (true, None);
            }
            if weekday == schedule.alt_weekday {
                // Config validation prevents malformed anchors. The default keeps this pure resolver safe
                // for callers constructing an unvalidated config directly as well.
                let anchor = NaiveDate::parse_from_str(&schedule.anchor_date, "%Y-%m-%d")
                    .unwrap_or_else(|_| NaiveDate::from_ymd_opt(2026, 1, 3).unwrap());
                let date_monday =
                    date - Duration::days(date.weekday().num_days_from_monday().into());
                let anchor_monday =
                    anchor - Duration::days(anchor.weekday().num_days_from_monday().into());
                let even_week = (date_monday - anchor_monday).num_weeks().rem_euclid(2) == 0;
                let is_off = if even_week {
                    schedule.anchor_is_off
                } else {
                    !schedule.anchor_is_off
                };
                return (is_off, badge(is_off));
            }
            (false, if weekend { badge(false) } else { None })
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarCell {
    pub date: NaiveDate,
    pub in_month: bool,
    pub is_today: bool,
    pub lunar: String,
    pub solar_term: String,
    pub holiday: Option<HolidayDay>,
    pub color: Option<String>,
    pub has_notes: bool,
    pub unfinished_todos: usize,
    pub completed_todos: usize,
    pub is_rest_day: bool,
    pub badge: Option<DayBadgeKind>,
    pub schedule_override: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MonthView {
    pub year: i32,
    pub month: u32,
    /// Always six rows by seven columns, including adjacent-month dates.
    pub cells: Vec<CalendarCell>,
}

thread_local! {
    // Calendar labels are immutable. Retain at most roughly two years, not every date visited.
    static LABEL_CACHE: RefCell<BTreeMap<NaiveDate,(String,String)>> = const { RefCell::new(BTreeMap::new()) };
}

pub struct CalendarService;

impl CalendarService {
    pub fn month_grid(year: i32, month: u32, week_starts_monday: bool) -> Result<Vec<NaiveDate>> {
        ensure!((1901..=2100).contains(&year), "日历支持 1901 到 2100 年");
        let first = NaiveDate::from_ymd_opt(year, month, 1).context("月份无效")?;
        let offset = if week_starts_monday {
            first.weekday().num_days_from_monday()
        } else {
            first.weekday().num_days_from_sunday()
        };
        let start = first - Duration::days(offset.into());
        Ok((0..42).map(|i| start + Duration::days(i)).collect())
    }

    /// The civil date is interpreted in the Chinese calendar's UTC+8 convention.
    /// The crate's built-in holiday data is deliberately not used for official rest/work badges.
    pub fn lunar_label(date: NaiveDate) -> (String, String) {
        if !(1901..=2100).contains(&date.year()) {
            return (String::new(), String::new());
        }
        LABEL_CACHE.with(|cache| {
            if let Some(label) = cache.borrow().get(&date) {
                return label.clone();
            }
            let lunar = solar::from_ymd(date.year().into(), date.month().into(), date.day().into())
                .get_lunar();
            let day = lunar.get_day();
            let label = if day == 1 {
                format!("{}月", lunar.get_month_in_chinese())
            } else {
                lunar.get_day_in_chinese()
            };
            let value = (label, lunar.get_jie_qi());
            let mut cache = cache.borrow_mut();
            if cache.len() >= 800 {
                cache.clear();
            }
            cache.insert(date, value.clone());
            value
        })
    }

    pub fn month(
        year: i32,
        month: u32,
        today: NaiveDate,
        store: &Store,
        config: &AppConfig,
    ) -> Result<MonthView> {
        let dates = Self::month_grid(year, month, config.week_starts_monday)?;
        let summaries = store.day_summaries(dates[0], dates[41])?;
        let cells = dates
            .into_iter()
            .map(|date| {
                let (mut lunar, mut solar_term) = if config.show_lunar || config.show_solar_terms {
                    Self::lunar_label(date)
                } else {
                    (String::new(), String::new())
                };
                if !config.show_lunar {
                    lunar.clear();
                }
                if !config.show_solar_terms {
                    solar_term.clear();
                }
                let summary = summaries.get(&date).cloned().unwrap_or_default();
                let (is_rest_day, badge) = resolve_day_schedule(
                    date,
                    summary.holiday.as_ref(),
                    summary.schedule_override,
                    &config.schedule,
                );
                CalendarCell {
                    date,
                    in_month: date.month() == month && date.year() == year,
                    is_today: date == today,
                    lunar,
                    solar_term,
                    holiday: summary.holiday,
                    color: summary.color,
                    has_notes: summary.has_notes,
                    unfinished_todos: summary.unfinished_todos,
                    completed_todos: summary.completed_todos,
                    is_rest_day,
                    badge,
                    schedule_override: summary.schedule_override,
                }
            })
            .collect();
        Ok(MonthView { year, month, cells })
    }

    pub fn year(
        year: i32,
        today: NaiveDate,
        store: &Store,
        config: &AppConfig,
    ) -> Result<Vec<MonthView>> {
        (1..=12)
            .map(|month| Self::month(year, month, today, store, config))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn schedule_priority_and_badge_rules() {
        let saturday = date("2026-01-03");
        let sunday = date("2026-01-04");
        let monday = date("2026-01-05");
        let default = WorkScheduleConfig::default();
        assert_eq!(
            resolve_day_schedule(saturday, None, None, &default),
            (true, None)
        );
        assert_eq!(
            resolve_day_schedule(sunday, None, None, &default),
            (true, None)
        );
        assert_eq!(
            resolve_day_schedule(monday, None, None, &default),
            (false, None)
        );
        let official = HolidayDay {
            date: saturday,
            name: "调休".into(),
            is_off_day: false,
            source_year: 2026,
        };
        assert_eq!(
            resolve_day_schedule(saturday, Some(&official), None, &default),
            (false, Some(DayBadgeKind::Work))
        );
        assert_eq!(
            resolve_day_schedule(saturday, Some(&official), Some(true), &default),
            (true, Some(DayBadgeKind::Off))
        );
        assert_eq!(
            resolve_day_schedule(sunday, None, Some(false), &default),
            (false, Some(DayBadgeKind::Work))
        );
        let single = WorkScheduleConfig {
            mode: WorkScheduleMode::SingleSunday,
            ..default.clone()
        };
        assert_eq!(
            resolve_day_schedule(saturday, None, None, &single),
            (false, Some(DayBadgeKind::Work))
        );
        assert_eq!(
            resolve_day_schedule(sunday, None, None, &single),
            (true, None)
        );
        assert_eq!(
            resolve_day_schedule(monday, None, None, &single),
            (false, None)
        );
        let custom = WorkScheduleConfig {
            mode: WorkScheduleMode::CustomMonthly,
            ..default
        };
        assert_eq!(
            resolve_day_schedule(saturday, None, None, &custom),
            (true, None)
        );
        assert_eq!(
            resolve_day_schedule(monday, None, Some(true), &custom),
            (true, Some(DayBadgeKind::Off))
        );
        assert_eq!(
            serde_json::from_str::<DayBadgeKind>("\"off\"").unwrap(),
            DayBadgeKind::Off
        );
        assert_eq!(
            serde_json::to_string(&DayBadgeKind::Work).unwrap(),
            "\"work\""
        );
    }

    #[test]
    fn alternating_weeks_are_monday_based_in_both_directions() {
        let schedule = WorkScheduleConfig {
            mode: WorkScheduleMode::BigSmallWeek,
            ..WorkScheduleConfig::default()
        };
        for (day, off) in [
            ("2025-12-20", true),
            ("2025-12-27", false),
            ("2026-01-03", true),
            ("2026-01-10", false),
            ("2026-01-17", true),
            ("2026-02-07", false),
        ] {
            assert_eq!(
                resolve_day_schedule(date(day), None, None, &schedule),
                (
                    off,
                    Some(if off {
                        DayBadgeKind::Off
                    } else {
                        DayBadgeKind::Work
                    })
                ),
                "{day}"
            );
        }
        assert_eq!(
            resolve_day_schedule(date("2026-01-11"), None, None, &schedule),
            (true, None)
        );
        let reverse = WorkScheduleConfig {
            anchor_is_off: false,
            ..schedule.clone()
        };
        assert_eq!(
            resolve_day_schedule(date("2026-01-03"), None, None, &reverse),
            (false, Some(DayBadgeKind::Work))
        );
        let weekday_alt = WorkScheduleConfig {
            rest_weekday: 2,
            alt_weekday: 5,
            anchor_date: "2025-12-31".into(),
            ..schedule
        };
        assert_eq!(
            resolve_day_schedule(date("2026-01-02"), None, None, &weekday_alt),
            (true, Some(DayBadgeKind::Off))
        );
        assert_eq!(
            resolve_day_schedule(date("2026-01-03"), None, None, &weekday_alt),
            (false, Some(DayBadgeKind::Work))
        );
        assert_eq!(
            resolve_day_schedule(date("2026-01-04"), None, None, &weekday_alt),
            (false, Some(DayBadgeKind::Work))
        );
        assert_eq!(
            resolve_day_schedule(date("2026-01-06"), None, None, &weekday_alt),
            (true, None)
        );
    }

    #[test]
    fn manual_schedule_agrees_in_month_year_and_neighbor_cells() {
        let store = Store::open_memory().unwrap();
        let day = date("2026-01-03");
        store.set_schedule_override(day, Some(false)).unwrap();
        let config = AppConfig {
            show_lunar: false,
            show_solar_terms: false,
            ..AppConfig::default()
        };
        let january = CalendarService::month(2026, 1, day, &store, &config).unwrap();
        let december = CalendarService::month(2025, 12, day, &store, &config).unwrap();
        let year = CalendarService::year(2026, day, &store, &config).unwrap();
        for month in [&january, &december, &year[0]] {
            let cell = month.cells.iter().find(|cell| cell.date == day).unwrap();
            assert_eq!(cell.schedule_override, Some(false));
            assert!(!cell.is_rest_day);
            assert_eq!(cell.badge, Some(DayBadgeKind::Work));
        }
        store.set_schedule_override(day, None).unwrap();
        let month = CalendarService::month(2026, 1, day, &store, &config).unwrap();
        let cell = month.cells.iter().find(|cell| cell.date == day).unwrap();
        assert_eq!(cell.schedule_override, None);
        assert!(cell.is_rest_day);
        assert_eq!(cell.badge, None);
    }

    #[test]
    fn leap_year_and_week_start_keep_a_stable_six_row_grid() {
        let monday = CalendarService::month_grid(2024, 2, true).unwrap();
        assert_eq!(monday.len(), 42);
        assert_eq!(monday[0], NaiveDate::from_ymd_opt(2024, 1, 29).unwrap());
        assert!(monday.contains(&NaiveDate::from_ymd_opt(2024, 2, 29).unwrap()));
        let sunday = CalendarService::month_grid(2024, 2, false).unwrap();
        assert_eq!(sunday[0], NaiveDate::from_ymd_opt(2024, 1, 28).unwrap());
        assert!(CalendarService::month_grid(2024, 13, true).is_err());
    }

    #[test]
    fn lunar_new_year_and_solar_term_are_computed_offline() {
        let cny = NaiveDate::from_ymd_opt(2026, 2, 17).unwrap();
        assert_eq!(CalendarService::lunar_label(cny).0, "正月");
        let winter = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        assert_eq!(CalendarService::lunar_label(winter).1, "冬至");
    }

    #[test]
    fn todo_lifecycle_updates_month_and_year_summaries() {
        let store = Store::open_memory().unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let config = AppConfig {
            show_lunar: false,
            show_solar_terms: false,
            ..AppConfig::default()
        };
        let assert_counts = |unfinished, completed| {
            let month = CalendarService::month(2026, 12, date, &store, &config).unwrap();
            let year = CalendarService::year(2026, date, &store, &config).unwrap();
            for view in [&month, &year[11]] {
                let day = view.cells.iter().find(|day| day.date == date).unwrap();
                assert_eq!(day.unfinished_todos, unfinished);
                assert_eq!(day.completed_todos, completed);
            }
        };
        assert_counts(0, 0);
        let mut todo = store.add_todo(date, "确认日历标记").unwrap();
        assert_counts(1, 0);
        todo.is_done = true;
        store.update_todo(&todo).unwrap();
        assert_counts(0, 1);
        todo.is_done = false;
        store.update_todo(&todo).unwrap();
        assert_counts(1, 0);
        store.delete_todo(todo.id).unwrap();
        assert_counts(0, 0);
    }

    #[test]
    fn year_and_month_share_the_same_color_and_memo_summary() {
        let store = Store::open_memory().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        store.set_color(today, Some("#3186FF")).unwrap();
        store.set_note(today, "备忘").unwrap();
        store.add_todo(today, "待办").unwrap();
        let config = AppConfig {
            show_lunar: false,
            show_solar_terms: false,
            ..AppConfig::default()
        };
        let year = CalendarService::year(2026, today, &store, &config).unwrap();
        let day = year[11]
            .cells
            .iter()
            .find(|cell| cell.date == today)
            .unwrap();
        assert_eq!(day.color.as_deref(), Some("#3186FF"));
        assert!(day.has_notes);
        assert_eq!(day.unfinished_todos, 1);
        assert!(day.is_today);
    }
}
