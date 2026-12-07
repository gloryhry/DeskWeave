use crate::{AppConfig, HolidayDay, Store};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Duration, NaiveDate};
use lunar_rust::{
    lunar::LunarRefHelper,
    solar::{self, SolarRefHelper},
};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::BTreeMap};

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
