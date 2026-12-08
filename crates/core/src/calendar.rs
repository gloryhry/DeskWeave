use crate::{AppConfig, HolidayDay, Store, WorkScheduleConfig, WorkScheduleMode};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Duration, NaiveDate, Weekday};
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
    #[serde(default)]
    pub festival: String,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DayLabels {
    pub lunar: String,
    pub solar_term: String,
    pub festivals: Vec<&'static str>,
}

thread_local! {
    // Calendar labels are immutable. Retain at most roughly two years, not every date visited.
    static LABEL_CACHE: RefCell<BTreeMap<NaiveDate, DayLabels>> = const { RefCell::new(BTreeMap::new()) };
}

fn gregorian_festival(date: NaiveDate) -> Option<&'static str> {
    match (date.month(), date.day()) {
        (1, 1) => Some("元旦"),
        (3, 8) => Some("妇女节"),
        (3, 12) => Some("植树节"),
        (5, 1) => Some("劳动节"),
        (5, 4) => Some("青年节"),
        (6, 1) => Some("儿童节"),
        (7, 1) => Some("建党节"),
        (8, 1) => Some("建军节"),
        (9, 10) => Some("教师节"),
        (10, 1) => Some("国庆节"),
        _ => None,
    }
}

fn lunar_festival(month: i64, day: i64) -> Option<&'static str> {
    // Leap months are negative and deliberately do not repeat traditional festivals.
    match (month, day) {
        (1, 1) => Some("春节"),
        (1, 15) => Some("元宵节"),
        (2, 2) => Some("龙抬头"),
        (5, 5) => Some("端午节"),
        (7, 7) => Some("七夕"),
        (7, 15) => Some("中元节"),
        (8, 15) => Some("中秋节"),
        (9, 9) => Some("重阳节"),
        (12, 8) => Some("腊八节"),
        (12, 23) => Some("小年"),
        _ => None,
    }
}

fn popular_festival(date: NaiveDate) -> Option<&'static str> {
    match (date.month(), date.day()) {
        (2, 14) => Some("情人节"),
        (5, 8..=14) if date.weekday() == Weekday::Sun => Some("母亲节"),
        (6, 15..=21) if date.weekday() == Weekday::Sun => Some("父亲节"),
        (12, 24) => Some("平安夜"),
        (12, 25) => Some("圣诞节"),
        _ => None,
    }
}

fn is_lunar_new_year_eve(date: NaiveDate) -> bool {
    let Some(next) = date.succ_opt() else {
        return false;
    };
    if next.year() > 2100 {
        return false;
    }
    let lunar =
        solar::from_ymd(next.year().into(), next.month().into(), next.day().into()).get_lunar();
    lunar.get_month() == 1 && lunar.get_day() == 1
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
    /// Festival names use our offline rules, independently of official rest/work badges.
    pub fn day_labels(date: NaiveDate) -> DayLabels {
        if !(1901..=2100).contains(&date.year()) {
            return DayLabels::default();
        }
        LABEL_CACHE.with(|cache| {
            if let Some(labels) = cache.borrow().get(&date) {
                return labels.clone();
            }
            let lunar = solar::from_ymd(date.year().into(), date.month().into(), date.day().into())
                .get_lunar();
            let month = lunar.get_month();
            let day = lunar.get_day();
            let label = if day == 1 {
                format!("{}月", lunar.get_month_in_chinese())
            } else {
                lunar.get_day_in_chinese()
            };
            let solar_term = lunar.get_jie_qi();
            let mut festivals = Vec::new();
            festivals.extend(gregorian_festival(date));
            festivals.extend(lunar_festival(month, day));
            if solar_term == "清明" {
                festivals.push("清明节");
            }
            if month.abs() == 12 && day >= 29 && is_lunar_new_year_eve(date) {
                festivals.push("除夕");
            }
            festivals.extend(popular_festival(date));
            let labels = DayLabels {
                lunar: label,
                solar_term,
                festivals,
            };
            let mut cache = cache.borrow_mut();
            if cache.len() >= 800 {
                cache.clear();
            }
            cache.insert(date, labels.clone());
            labels
        })
    }

    pub fn lunar_label(date: NaiveDate) -> (String, String) {
        let labels = Self::day_labels(date);
        (labels.lunar, labels.solar_term)
    }

    pub fn festivals(date: NaiveDate) -> Vec<&'static str> {
        Self::day_labels(date).festivals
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
                let mut labels =
                    if config.show_lunar || config.show_solar_terms || config.show_festivals {
                        Self::day_labels(date)
                    } else {
                        DayLabels::default()
                    };
                if !config.show_lunar {
                    labels.lunar.clear();
                }
                if !config.show_solar_terms {
                    labels.solar_term.clear();
                }
                let festival = if config.show_festivals {
                    labels
                        .festivals
                        .first()
                        .copied()
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    String::new()
                };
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
                    lunar: labels.lunar,
                    solar_term: labels.solar_term,
                    festival,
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
    fn festivals_follow_priority_and_rules() {
        let cases: &[(&str, &[&str])] = &[
            ("2020-10-01", &["国庆节", "中秋节"]),
            ("2010-02-14", &["春节", "情人节"]),
            ("2014-02-14", &["元宵节", "情人节"]),
            ("2024-02-09", &["除夕"]),
            ("2025-01-28", &["除夕"]),
            ("2026-02-16", &["除夕"]),
            ("2018-02-15", &["除夕"]),
            ("2018-02-14", &["情人节"]),
            ("2026-02-15", &[]),
            ("2026-02-17", &["春节"]),
            ("2023-02-21", &["龙抬头"]),
            ("2023-03-23", &[]),
            ("2026-05-10", &["母亲节"]),
            ("2026-05-03", &[]),
            ("2026-06-21", &["父亲节"]),
            ("2026-06-19", &["端午节"]),
            ("2026-09-25", &["中秋节"]),
            ("2026-01-01", &["元旦"]),
            ("2026-12-24", &["平安夜"]),
            ("2026-12-25", &["圣诞节"]),
        ];
        for &(text, expected) in cases {
            assert_eq!(CalendarService::festivals(date(text)), expected, "{text}");
        }
        let mut qingming_days = 0;
        for day in 4..=6 {
            let date = NaiveDate::from_ymd_opt(2026, 4, day).unwrap();
            let labels = CalendarService::day_labels(date);
            if labels.solar_term == "清明" {
                qingming_days += 1;
                assert_eq!(labels.festivals, ["清明节"], "{date}");
            } else {
                assert!(labels.festivals.is_empty(), "{date}");
            }
        }
        assert_eq!(qingming_days, 1);
    }

    #[test]
    fn month_cells_expose_top_festival_independent_of_lunar_toggle() {
        let store = Store::open_memory().unwrap();
        let date = date("2020-10-01");
        let mut config = AppConfig {
            show_lunar: false,
            show_solar_terms: false,
            show_festivals: true,
            ..AppConfig::default()
        };
        let month = CalendarService::month(2020, 10, date, &store, &config).unwrap();
        let cell = month.cells.iter().find(|cell| cell.date == date).unwrap();
        assert_eq!(cell.festival, "国庆节");
        assert!(cell.lunar.is_empty());
        assert!(cell.solar_term.is_empty());
        config.show_festivals = false;
        let month = CalendarService::month(2020, 10, date, &store, &config).unwrap();
        let cell = month.cells.iter().find(|cell| cell.date == date).unwrap();
        assert!(cell.festival.is_empty());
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
