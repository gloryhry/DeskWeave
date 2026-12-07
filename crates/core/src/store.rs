use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, time::Duration};

const SCHEMA_VERSION: i64 = 2;
const SCHEMA: &str = include_str!("../../../db/schema.sql");

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PartitionKind {
    Folder,
    Virtual,
}

impl PartitionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Virtual => "virtual",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Partition {
    pub id: i64,
    pub title: String,
    pub kind: PartitionKind,
    pub target_path: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub opacity: f32,
    pub collapsed: bool,
    pub hidden: bool,
    pub sort_order: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShellItem {
    pub id: i64,
    pub partition_id: i64,
    pub parsing_name: String,
    pub display_name: Option<String>,
    pub sort_order: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Todo {
    pub id: i64,
    pub date: NaiveDate,
    pub content: String,
    pub is_done: bool,
    pub sort_order: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HolidayDay {
    pub date: NaiveDate,
    pub name: String,
    pub is_off_day: bool,
    pub source_year: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DayData {
    pub date: NaiveDate,
    pub note: String,
    pub todos: Vec<Todo>,
    pub color: Option<String>,
    pub holiday: Option<HolidayDay>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DaySummary {
    pub color: Option<String>,
    pub holiday: Option<HolidayDay>,
    pub has_notes: bool,
    pub unfinished_todos: usize,
    pub completed_todos: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HolidaySyncStatus {
    pub year: i32,
    pub papers: Vec<String>,
    pub source_url: String,
    pub etag: Option<String>,
    pub content_hash: String,
    /// ready / not_published / error / pending.
    pub status: String,
    pub last_checked: Option<String>,
    pub last_success: Option<String>,
    pub last_error: Option<String>,
}

/// Keep a Store on its owning thread. Background jobs open a separate connection.
pub struct Store {
    connection: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(path).context("打开本地数据库失败")?;
        Self::from_connection(connection)
    }

    pub fn open_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(connection: Connection) -> Result<Self> {
        connection.busy_timeout(Duration::from_secs(3))?;
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;",
        )?;
        let mut store = Self { connection };
        store.migrate()?;
        Ok(store)
    }

    fn has_column(&self, table: &str, column: &str) -> Result<bool> {
        // table names here are internal constants, never user input.
        let mut statement = self
            .connection
            .prepare(&format!("PRAGMA table_info({table})"))?;
        let columns = statement.query_map([], |row| row.get::<_, String>(1))?;
        for value in columns {
            if value? == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(
            version <= SCHEMA_VERSION,
            "数据库版本较新，请使用新版 bizhi 打开"
        );
        let old_partitions = self.has_column("partitions", "id")?;
        let needs_hidden = old_partitions && !self.has_column("partitions", "hidden")?;
        let old_holidays =
            self.has_column("holidays", "year")? && !self.has_column("holidays", "source_year")?;
        let transaction = self.connection.transaction()?;
        if old_holidays {
            transaction.execute_batch("ALTER TABLE holidays RENAME TO holidays_legacy;")?;
        }
        if needs_hidden {
            transaction.execute_batch(
                "ALTER TABLE partitions ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        transaction.execute_batch(SCHEMA)?;
        if old_holidays {
            transaction.execute_batch(
                "INSERT OR IGNORE INTO holiday_sources(year,status) SELECT DISTINCT year,'ready' FROM holidays_legacy;
                 INSERT OR REPLACE INTO holidays(source_year,date,name,is_off_day)
                 SELECT year,date,name,is_off_day FROM holidays_legacy;
                 DROP TABLE holidays_legacy;"
            )?;
        }
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn partitions(&self) -> Result<Vec<Partition>> {
        let mut query = self.connection.prepare(
            "SELECT id,title,kind,target_path,x,y,width,height,opacity,collapsed,hidden,sort_order FROM partitions ORDER BY sort_order,id"
        )?;
        Ok(query
            .query_map([], partition_from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_partition(
        &self,
        title: &str,
        kind: PartitionKind,
        target_path: Option<&str>,
    ) -> Result<Partition> {
        let next: i32 = self.connection.query_row(
            "SELECT COALESCE(MAX(sort_order)+1,0) FROM partitions",
            [],
            |row| row.get(0),
        )?;
        let mut partition = Partition {
            id: 0,
            title: title.trim().into(),
            kind,
            target_path: target_path.map(str::to_owned),
            x: 24.0 + (next % 3) as f32 * 280.0,
            y: 24.0 + (next / 3) as f32 * 220.0,
            width: 260.0,
            height: 200.0,
            opacity: 0.72,
            collapsed: false,
            hidden: false,
            sort_order: next,
        };
        validate_partition(&partition)?;
        self.connection.execute(
            "INSERT INTO partitions(title,kind,target_path,x,y,width,height,opacity,collapsed,hidden,sort_order) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![partition.title,kind.as_str(),partition.target_path,partition.x,partition.y,partition.width,partition.height,partition.opacity,false,false,next]
        )?;
        partition.id = self.connection.last_insert_rowid();
        Ok(partition)
    }

    pub fn save_partition(&self, partition: &Partition) -> Result<()> {
        validate_partition(partition)?;
        let count = self.connection.execute(
            "UPDATE partitions SET title=?2,kind=?3,target_path=?4,x=?5,y=?6,width=?7,height=?8,opacity=?9,collapsed=?10,hidden=?11,sort_order=?12,updated_at=datetime('now') WHERE id=?1",
            params![partition.id,partition.title,partition.kind.as_str(),partition.target_path,partition.x,partition.y,partition.width,partition.height,partition.opacity,partition.collapsed,partition.hidden,partition.sort_order]
        )?;
        ensure!(count == 1, "分区不存在");
        Ok(())
    }

    /// Removes references only. This never accesses the referenced filesystem entries.
    pub fn delete_partition(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM partitions WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn items(&self, partition_id: i64) -> Result<Vec<ShellItem>> {
        let mut query = self.connection.prepare("SELECT id,partition_id,file_path,display_name,sort_order FROM partition_items WHERE partition_id=?1 ORDER BY sort_order,id")?;
        Ok(query
            .query_map([partition_id], item_from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn all_items(&self) -> Result<Vec<ShellItem>> {
        let mut query = self.connection.prepare("SELECT id,partition_id,file_path,display_name,sort_order FROM partition_items ORDER BY partition_id,sort_order,id")?;
        Ok(query
            .query_map([], item_from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_item(
        &self,
        partition_id: i64,
        parsing_name: &str,
        display_name: Option<&str>,
    ) -> Result<ShellItem> {
        ensure!(
            !parsing_name.is_empty() && !parsing_name.contains('\0'),
            "文件或 Shell 项目路径无效"
        );
        if let Some(existing) = self
            .items(partition_id)?
            .into_iter()
            .find(|item| item.parsing_name == parsing_name)
        {
            return Ok(existing);
        }
        let order: i32 = self.connection.query_row(
            "SELECT COALESCE(MAX(sort_order)+1,0) FROM partition_items WHERE partition_id=?1",
            [partition_id],
            |row| row.get(0),
        )?;
        self.connection.execute("INSERT INTO partition_items(partition_id,file_path,display_name,sort_order) VALUES(?1,?2,?3,?4)", params![partition_id,parsing_name,display_name,order])?;
        Ok(ShellItem {
            id: self.connection.last_insert_rowid(),
            partition_id,
            parsing_name: parsing_name.into(),
            display_name: display_name.map(str::to_owned),
            sort_order: order,
        })
    }

    /// One-time semantic migration of preset colors; user-defined colors stay intact.
    pub fn migrate_palette_v2(&self) -> Result<()> {
        if self.get_state("palette_v2_migrated")?.as_deref() == Some("1") {
            return Ok(());
        }
        let old = [
            "#6EA8FE", "#55CFA3", "#F2C66D", "#FF9B76", "#EC83B7", "#AA94F1", "#71D3DE", "#A8B4C9",
        ];
        let new = [
            "#FC4A46", "#FF890E", "#F4D620", "#4DBF68", "#029DA1", "#0A7CDF", "#A74FC7", "#B9BFCD",
        ];
        let transaction = self.connection.unchecked_transaction()?;
        for (before, after) in old.into_iter().zip(new) {
            transaction.execute(
                "UPDATE calendar_colors SET color_hex=?1 WHERE UPPER(color_hex)=?2",
                params![after, before],
            )?;
        }
        transaction.execute(
            "INSERT OR REPLACE INTO app_state(key,value) VALUES('palette_v2_migrated','1')",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Persist a visual ordering without touching any underlying filesystem item.
    /// Desktop enumeration items are recorded as references only when first reordered.
    pub fn reorder_items(&self, partition_id: i64, ordered: &[(String, String)]) -> Result<()> {
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM partitions WHERE id=?1)",
            [partition_id],
            |r| r.get(0),
        )?;
        ensure!(exists, "分区不存在");
        let mut seen = std::collections::HashSet::new();
        for (name, _) in ordered {
            ensure!(
                !name.is_empty() && !name.contains('\0') && seen.insert(name),
                "条目路径无效或重复"
            );
        }
        let transaction = self.connection.unchecked_transaction()?;
        for (index, (name, display)) in ordered.iter().enumerate() {
            let index = i32::try_from(index).context("分区条目过多")?;
            let changed = transaction.execute(
                "UPDATE partition_items SET sort_order=?3,display_name=?4 WHERE partition_id=?1 AND file_path=?2",
                params![partition_id, name, index, display],
            )?;
            if changed == 0 {
                transaction.execute(
                    "INSERT INTO partition_items(partition_id,file_path,display_name,sort_order) VALUES(?1,?2,?3,?4)",
                    params![partition_id, name, display, index],
                )?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn delete_item(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM partition_items WHERE id=?1", [id])?;
        Ok(())
    }

    /// Classification changes only the containing group, not the underlying Shell item.
    pub fn move_item(&self, id: i64, target_partition_id: i64) -> Result<()> {
        let count = self.connection.execute(
            "UPDATE partition_items SET partition_id=?2,sort_order=(SELECT COALESCE(MAX(sort_order)+1,0) FROM partition_items WHERE partition_id=?2) WHERE id=?1",
            params![id,target_partition_id]
        )?;
        ensure!(count == 1, "分组项目不存在");
        Ok(())
    }

    pub fn day(&self, date: NaiveDate) -> Result<DayData> {
        let date_text = date.to_string();
        let note = self
            .connection
            .query_row(
                "SELECT content FROM calendar_notes WHERE date=?1",
                [&date_text],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let color = self
            .connection
            .query_row(
                "SELECT color_hex FROM calendar_colors WHERE date=?1",
                [&date_text],
                |row| row.get(0),
            )
            .optional()?;
        let mut query = self.connection.prepare("SELECT id,content,is_done,sort_order FROM calendar_memos WHERE date=?1 ORDER BY sort_order,id")?;
        let todos = query
            .query_map([&date_text], |row| {
                Ok(Todo {
                    id: row.get(0)?,
                    date,
                    content: row.get(1)?,
                    is_done: row.get(2)?,
                    sort_order: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(DayData {
            date,
            note,
            todos,
            color,
            holiday: self.holiday(date)?,
        })
    }

    pub fn set_note(&self, date: NaiveDate, content: &str) -> Result<()> {
        ensure!(content.len() <= 1024 * 1024, "单日笔记不能超过 1 MB");
        if content.trim().is_empty() {
            self.connection.execute(
                "DELETE FROM calendar_notes WHERE date=?1",
                [date.to_string()],
            )?;
        } else {
            self.connection.execute("INSERT INTO calendar_notes(date,content) VALUES(?1,?2) ON CONFLICT(date) DO UPDATE SET content=excluded.content,updated_at=datetime('now')", params![date.to_string(),content])?;
        }
        Ok(())
    }

    pub fn add_todo(&self, date: NaiveDate, content: &str) -> Result<Todo> {
        ensure!(
            !content.trim().is_empty() && content.len() <= 65536,
            "待办内容为空或过长"
        );
        let order: i32 = self.connection.query_row(
            "SELECT COALESCE(MAX(sort_order)+1,0) FROM calendar_memos WHERE date=?1",
            [date.to_string()],
            |row| row.get(0),
        )?;
        self.connection.execute(
            "INSERT INTO calendar_memos(date,content,sort_order) VALUES(?1,?2,?3)",
            params![date.to_string(), content, order],
        )?;
        Ok(Todo {
            id: self.connection.last_insert_rowid(),
            date,
            content: content.into(),
            is_done: false,
            sort_order: order,
        })
    }

    pub fn update_todo(&self, todo: &Todo) -> Result<()> {
        ensure!(
            !todo.content.trim().is_empty() && todo.content.len() <= 65536,
            "待办内容为空或过长"
        );
        let count = self.connection.execute("UPDATE calendar_memos SET date=?2,content=?3,is_done=?4,sort_order=?5,updated_at=datetime('now') WHERE id=?1", params![todo.id,todo.date.to_string(),todo.content,todo.is_done,todo.sort_order])?;
        ensure!(count == 1, "待办不存在");
        Ok(())
    }

    pub fn delete_todo(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM calendar_memos WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn set_color(&self, date: NaiveDate, color: Option<&str>) -> Result<()> {
        if let Some(value) = color {
            ensure!(valid_color(value), "颜色必须为 #RRGGBB 格式");
            self.connection.execute("INSERT INTO calendar_colors(date,color_hex) VALUES(?1,?2) ON CONFLICT(date) DO UPDATE SET color_hex=excluded.color_hex,updated_at=datetime('now')", params![date.to_string(),value.to_ascii_uppercase()])?;
        } else {
            self.connection.execute(
                "DELETE FROM calendar_colors WHERE date=?1",
                [date.to_string()],
            )?;
        }
        Ok(())
    }

    pub fn holiday(&self, date: NaiveDate) -> Result<Option<HolidayDay>> {
        Ok(self.connection.query_row("SELECT name,is_off_day,source_year FROM holidays WHERE date=?1 ORDER BY source_year DESC LIMIT 1", [date.to_string()], |row| Ok(HolidayDay {date,name:row.get(0)?,is_off_day:row.get(1)?,source_year:row.get(2)?})).optional()?)
    }

    /// Four range queries avoid one database request per visible calendar cell.
    pub fn day_summaries(
        &self,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<BTreeMap<NaiveDate, DaySummary>> {
        let mut result = BTreeMap::<NaiveDate, DaySummary>::new();
        let bounds = [start.to_string(), end.to_string()];
        let mut colors = self
            .connection
            .prepare("SELECT date,color_hex FROM calendar_colors WHERE date BETWEEN ?1 AND ?2")?;
        for row in colors.query_map(params![bounds[0], bounds[1]], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (date, color) = row?;
            result.entry(parse_date(&date)?).or_default().color = Some(color);
        }
        let mut notes = self.connection.prepare(
            "SELECT date FROM calendar_notes WHERE date BETWEEN ?1 AND ?2 AND length(trim(content, char(9, 10, 13, 32))) > 0",
        )?;
        for row in notes.query_map(params![bounds[0], bounds[1]], |row| row.get::<_, String>(0))? {
            result.entry(parse_date(&row?)?).or_default().has_notes = true;
        }
        let mut todos = self.connection.prepare("SELECT date,is_done,COUNT(*) FROM calendar_memos WHERE date BETWEEN ?1 AND ?2 GROUP BY date,is_done")?;
        for row in todos.query_map(params![bounds[0], bounds[1]], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })? {
            let (date, done, count) = row?;
            let count = usize::try_from(count).context("待办统计数量无效")?;
            let summary = result.entry(parse_date(&date)?).or_default();
            if done {
                summary.completed_todos = count;
            } else {
                summary.unfinished_todos = count;
            }
        }
        let mut holidays = self.connection.prepare("SELECT date,name,is_off_day,source_year FROM holidays WHERE date BETWEEN ?1 AND ?2 ORDER BY source_year ASC")?;
        for row in holidays.query_map(params![bounds[0], bounds[1]], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, i32>(3)?,
            ))
        })? {
            let (text, name, is_off_day, source_year) = row?;
            let date = parse_date(&text)?;
            result.entry(date).or_default().holiday = Some(HolidayDay {
                date,
                name,
                is_off_day,
                source_year,
            });
        }
        Ok(result)
    }

    pub fn sync_status(&self, year: i32) -> Result<Option<HolidaySyncStatus>> {
        let value = self.connection.query_row(
            "SELECT year,papers_json,source_url,etag,content_hash,status,last_checked,last_success,last_error FROM holiday_sources WHERE year=?1",
            [year], |row| Ok((row.get::<_,i32>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,String>(4)?,row.get::<_,String>(5)?,row.get::<_,Option<String>>(6)?,row.get::<_,Option<String>>(7)?,row.get::<_,Option<String>>(8)?))
        ).optional()?;
        Ok(value.map(
            |(
                year,
                papers,
                source_url,
                etag,
                content_hash,
                status,
                last_checked,
                last_success,
                last_error,
            )| HolidaySyncStatus {
                year,
                papers: serde_json::from_str(&papers).unwrap_or_default(),
                source_url,
                etag,
                content_hash,
                status,
                last_checked,
                last_success,
                last_error,
            },
        ))
    }

    pub fn holiday_statuses(&self) -> Result<Vec<HolidaySyncStatus>> {
        let mut query = self
            .connection
            .prepare("SELECT year FROM holiday_sources ORDER BY year")?;
        let years = query
            .query_map([], |row| row.get::<_, i32>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        years
            .into_iter()
            .filter_map(|year| self.sync_status(year).transpose())
            .collect()
    }

    pub(crate) fn replace_holidays(
        &mut self,
        year: i32,
        papers: &[String],
        days: &[HolidayDay],
        source_url: &str,
        etag: Option<&str>,
        hash: &str,
    ) -> Result<()> {
        ensure!(
            !papers.is_empty() && !days.is_empty(),
            "节假日尚未公布，不能覆盖已有缓存"
        );
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO holiday_sources(year,papers_json,source_url,etag,content_hash,status,last_checked,last_success) VALUES(?1,?2,?3,?4,?5,'ready',?6,?6)
             ON CONFLICT(year) DO UPDATE SET papers_json=excluded.papers_json,source_url=excluded.source_url,etag=excluded.etag,content_hash=excluded.content_hash,status='ready',last_checked=excluded.last_checked,last_success=excluded.last_success,last_error=NULL",
            params![year,serde_json::to_string(papers)?,source_url,etag,hash,Utc::now().to_rfc3339()]
        )?;
        transaction.execute("DELETE FROM holidays WHERE source_year=?1", [year])?;
        {
            let mut statement = transaction.prepare(
                "INSERT INTO holidays(source_year,date,name,is_off_day) VALUES(?1,?2,?3,?4)",
            )?;
            for day in days {
                ensure!(
                    day.source_year == year && (year - 1..=year + 1).contains(&day.date.year()),
                    "公告年份与日期不匹配"
                );
                statement.execute(params![
                    year,
                    day.date.to_string(),
                    day.name,
                    day.is_off_day
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn mark_sync(&self, year: i32, status: &str, error: Option<&str>) -> Result<()> {
        self.connection.execute(
            "INSERT INTO holiday_sources(year,status,last_checked,last_error) VALUES(?1,?2,?3,?4)
             ON CONFLICT(year) DO UPDATE SET status=CASE WHEN holiday_sources.last_success IS NOT NULL AND excluded.status='not_published' THEN holiday_sources.status ELSE excluded.status END,last_checked=excluded.last_checked,last_error=excluded.last_error",
            params![year,status,Utc::now().to_rfc3339(),error]
        )?;
        Ok(())
    }

    pub fn get_state(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row("SELECT value FROM app_state WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_state(&self, key: &str, value: &str) -> Result<()> {
        self.connection.execute("INSERT INTO app_state(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;
        Ok(())
    }

    /// Uses SQLite's online backup API; committed WAL data is included.
    pub fn backup_to(&self, destination: &Path) -> Result<()> {
        ensure!(!destination.exists(), "备份目标已存在，请使用新文件名");
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut output = Connection::open(destination)?;
        let result = (|| -> Result<()> {
            let backup = rusqlite::backup::Backup::new(&self.connection, &mut output)?;
            backup.run_to_completion(128, Duration::from_millis(5), None)?;
            Ok(())
        })();
        if result.is_err() {
            drop(output);
            let _ = std::fs::remove_file(destination);
        }
        result
    }

    /// Validate a copy before SQLite atomically replaces the running connection's contents.
    /// The caller should first back up the current database and reload application state after success.
    pub fn restore_from(&mut self, source: &Path) -> Result<()> {
        ensure!(source.is_file(), "备份文件不存在");
        let imported =
            Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let check: String = imported.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        ensure!(check == "ok", "备份数据库完整性检查失败");
        let version: i64 = imported.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(version <= SCHEMA_VERSION, "备份由更高版本创建");
        // Mandatory tables distinguish an application backup from an arbitrary SQLite database.
        for table in [
            "partitions",
            "partition_items",
            "calendar_memos",
            "calendar_colors",
            "holidays",
        ] {
            let exists: bool = imported.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )?;
            ensure!(exists, "不是 bizhi 数据备份：缺少 {table}");
        }
        // Migrate an in-memory copy first, so malformed or incompatible backups leave live data untouched.
        let mut staging = Connection::open_in_memory()?;
        {
            let backup = rusqlite::backup::Backup::new(&imported, &mut staging)?;
            backup.run_to_completion(128, Duration::from_millis(1), None)?;
        }
        let staged = Self::from_connection(staging)?;
        staged.validate_import()?;
        {
            let backup = rusqlite::backup::Backup::new(&staged.connection, &mut self.connection)?;
            backup.run_to_completion(128, Duration::from_millis(1), None)?;
        }
        self.connection
            .execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")?;
        Ok(())
    }

    fn validate_import(&self) -> Result<()> {
        for partition in self.partitions()? {
            validate_partition(&partition)?;
        }
        for item in self.all_items()? {
            ensure!(
                !item.parsing_name.is_empty() && !item.parsing_name.contains('\0'),
                "备份中的项目引用无效"
            );
        }
        let mut foreign_keys = self.connection.prepare("PRAGMA foreign_key_check")?;
        ensure!(
            foreign_keys.query([])?.next()?.is_none(),
            "备份存在无效的分区或节假日引用"
        );
        for table in [
            "calendar_memos",
            "calendar_notes",
            "calendar_colors",
            "holidays",
        ] {
            let mut statement = self
                .connection
                .prepare(&format!("SELECT date FROM {table}"))?;
            for row in statement.query_map([], |row| row.get::<_, String>(0))? {
                parse_date(&row?)?;
            }
        }
        let mut statement = self
            .connection
            .prepare("SELECT color_hex FROM calendar_colors")?;
        for row in statement.query_map([], |row| row.get::<_, String>(0))? {
            ensure!(valid_color(&row?), "备份中存在无效的日期颜色");
        }
        let invalid:i64=self.connection.query_row("SELECT (SELECT COUNT(*) FROM calendar_memos WHERE is_done NOT IN(0,1))+(SELECT COUNT(*) FROM holidays WHERE is_off_day NOT IN(0,1))",[],|row|row.get(0))?;
        ensure!(invalid == 0, "备份中存在无效的布尔值");
        Ok(())
    }
}

pub fn valid_color(color: &str) -> bool {
    color.len() == 7
        && color.as_bytes()[0] == b'#'
        && color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

fn validate_partition(value: &Partition) -> Result<()> {
    ensure!(
        !value.title.trim().is_empty() && value.title.chars().count() <= 100,
        "分区名称需要 1 到 100 个字符"
    );
    ensure!(
        [value.x, value.y, value.width, value.height, value.opacity]
            .iter()
            .all(|v| v.is_finite()),
        "分区坐标无效"
    );
    ensure!(
        value.width > 0.0 && value.height > 0.0 && (0.0..=1.0).contains(&value.opacity),
        "分区大小或透明度无效"
    );
    if value.kind == PartitionKind::Folder {
        ensure!(
            value.target_path.as_ref().is_some_and(|p| !p.is_empty()),
            "文件夹分区需要绑定目录"
        );
    }
    Ok(())
}

fn partition_from_row(row: &Row<'_>) -> rusqlite::Result<Partition> {
    let kind: String = row.get(2)?;
    Ok(Partition {
        id: row.get(0)?,
        title: row.get(1)?,
        kind: if kind == "folder" {
            PartitionKind::Folder
        } else {
            PartitionKind::Virtual
        },
        target_path: row.get(3)?,
        x: row.get(4)?,
        y: row.get(5)?,
        width: row.get(6)?,
        height: row.get(7)?,
        opacity: row.get(8)?,
        collapsed: row.get(9)?,
        hidden: row.get(10)?,
        sort_order: row.get(11)?,
    })
}

fn item_from_row(row: &Row<'_>) -> rusqlite::Result<ShellItem> {
    Ok(ShellItem {
        id: row.get(0)?,
        partition_id: row.get(1)?,
        parsing_name: row.get(2)?,
        display_name: row.get(3)?,
        sort_order: row.get(4)?,
    })
}

fn parse_date(date: &str) -> Result<NaiveDate> {
    let parsed = NaiveDate::parse_from_str(date, "%Y-%m-%d").context("数据库日期无效")?;
    ensure!(
        parsed.to_string() == date,
        "数据库日期必须为 YYYY-MM-DD 格式"
    );
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> NaiveDate {
        parse_date(text).unwrap()
    }

    #[test]
    fn reference_group_moves_preserve_shell_names_and_cascade_only_references() {
        let store = Store::open_memory().unwrap();
        let desktop = store
            .add_partition("桌面", PartitionKind::Virtual, None)
            .unwrap();
        let group = store
            .add_partition("工作", PartitionKind::Virtual, None)
            .unwrap();
        let name = "::{645FF040-5081-101B-9F08-00AA002F954E}";
        let item = store.add_item(desktop.id, name, Some("回收站")).unwrap();
        assert_eq!(store.add_item(desktop.id, name, None).unwrap().id, item.id);
        store.move_item(item.id, group.id).unwrap();
        assert!(store.items(desktop.id).unwrap().is_empty());
        assert_eq!(store.items(group.id).unwrap()[0].parsing_name, name);
        store.delete_partition(group.id).unwrap();
        assert!(store.all_items().unwrap().is_empty());
    }

    #[test]
    fn palette_migration_is_once_only_and_preserves_custom_colors() {
        let store = Store::open_memory().unwrap();
        let old = [
            "#6ea8fe", "#55CFA3", "#F2C66D", "#FF9B76", "#EC83B7", "#AA94F1", "#71D3DE", "#A8B4C9",
        ];
        let new = [
            "#FC4A46", "#FF890E", "#F4D620", "#4DBF68", "#029DA1", "#0A7CDF", "#A74FC7", "#B9BFCD",
        ];
        let first = date("2026-12-01");
        for (n, hex) in old.iter().enumerate() {
            store
                .set_color(first + chrono::Duration::days(n as i64), Some(hex))
                .unwrap();
        }
        let custom = date("2026-12-09");
        store.set_color(custom, Some("#123456")).unwrap();
        store.migrate_palette_v2().unwrap();
        for (n, hex) in new.iter().enumerate() {
            assert_eq!(
                store
                    .day(first + chrono::Duration::days(n as i64))
                    .unwrap()
                    .color
                    .as_deref(),
                Some(*hex)
            );
        }
        assert_eq!(store.day(custom).unwrap().color.as_deref(), Some("#123456"));
        store.set_color(custom, Some(old[0])).unwrap();
        store.migrate_palette_v2().unwrap();
        assert_eq!(store.day(custom).unwrap().color.as_deref(), Some("#6EA8FE"));
    }

    #[test]
    fn visual_item_order_persists_and_new_desktop_items_become_references() {
        let store = Store::open_memory().unwrap();
        let desktop = store
            .add_partition("桌面", PartitionKind::Virtual, None)
            .unwrap();
        let group = store
            .add_partition("工作", PartitionKind::Virtual, None)
            .unwrap();
        store.add_item(group.id, "C:\\a.txt", Some("A")).unwrap();
        store.add_item(group.id, "C:\\b.txt", Some("B")).unwrap();
        let ordered = vec![
            ("C:\\b.txt".into(), "B".into()),
            ("C:\\a.txt".into(), "A".into()),
        ];
        store.reorder_items(group.id, &ordered).unwrap();
        assert_eq!(
            store
                .items(group.id)
                .unwrap()
                .iter()
                .map(|i| i.parsing_name.clone())
                .collect::<Vec<_>>(),
            vec!["C:\\b.txt", "C:\\a.txt"]
        );
        store.reorder_items(desktop.id, &ordered).unwrap();
        store.reorder_items(desktop.id, &ordered).unwrap();
        assert_eq!(store.items(desktop.id).unwrap().len(), 2);
        assert!(
            store
                .reorder_items(desktop.id, &[ordered[0].clone(), ordered[0].clone()])
                .is_err()
        );
    }

    #[test]
    fn notes_todos_colors_have_independent_lifecycles() {
        let store = Store::open_memory().unwrap();
        let day = date("2026-12-07");
        store.set_note(day, "中文输入与换行\n第二行").unwrap();
        let mut todo = store.add_todo(day, "交付软件").unwrap();
        todo.is_done = true;
        store.update_todo(&todo).unwrap();
        store.set_color(day, Some("#aBcD12")).unwrap();
        let value = store.day(day).unwrap();
        assert_eq!(value.color.as_deref(), Some("#ABCD12"));
        assert!(value.todos[0].is_done);
        let summaries = store.day_summaries(day, day).unwrap();
        assert_eq!(summaries[&day].completed_todos, 1);
        assert!(summaries[&day].has_notes);
        assert!(store.set_color(day, Some("#GG0000")).is_err());
        store.set_note(day, "").unwrap();
        store.set_color(day, None).unwrap();
        store.delete_todo(todo.id).unwrap();
        assert!(store.day_summaries(day, day).unwrap().is_empty());
    }

    #[test]
    fn whitespace_only_notes_are_cleared_and_legacy_summaries_stay_empty() {
        let store = Store::open_memory().unwrap();
        let day = date("2026-12-07");
        store.set_note(day, "中文随记\n第二行").unwrap();
        assert!(store.day_summaries(day, day).unwrap()[&day].has_notes);

        store.set_note(day, "  \r\n\t ").unwrap();
        assert!(store.day(day).unwrap().note.is_empty());
        assert!(store.day_summaries(day, day).unwrap().is_empty());
        let rows: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM calendar_notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);

        // Old databases may contain blank notes written before normalization.
        store
            .connection
            .execute(
                "INSERT INTO calendar_notes(date,content) VALUES(?1,?2)",
                params![day.to_string(), " \t\r\n "],
            )
            .unwrap();
        assert!(store.day_summaries(day, day).unwrap().is_empty());
        store.set_note(day, " \r\n保留正文与格式\t ").unwrap();
        assert_eq!(store.day(day).unwrap().note, " \r\n保留正文与格式\t ");
        assert!(store.day_summaries(day, day).unwrap()[&day].has_notes);
    }

    #[test]
    fn later_announcement_can_override_december_without_losing_other_years() {
        let mut store = Store::open_memory().unwrap();
        let day = date("2026-12-31");
        let papers = vec!["https://www.gov.cn/test.htm".to_owned()];
        store
            .replace_holidays(
                2026,
                &papers,
                &[HolidayDay {
                    date: day,
                    name: "旧安排".into(),
                    is_off_day: false,
                    source_year: 2026,
                }],
                "source",
                None,
                "",
            )
            .unwrap();
        store
            .replace_holidays(
                2027,
                &papers,
                &[HolidayDay {
                    date: day,
                    name: "元旦".into(),
                    is_off_day: true,
                    source_year: 2027,
                }],
                "source",
                None,
                "",
            )
            .unwrap();
        assert!(store.holiday(day).unwrap().unwrap().is_off_day);
        assert!(
            store
                .replace_holidays(2027, &[], &[], "", None, "")
                .is_err()
        );
        assert_eq!(store.holiday(day).unwrap().unwrap().source_year, 2027);
        let invalid = HolidayDay {
            date: day,
            name: "a".into(),
            is_off_day: false,
            source_year: 2025,
        };
        assert!(
            store
                .replace_holidays(2027, &papers, &[invalid], "", None, "")
                .is_err()
        );
        assert!(store.holiday(day).unwrap().unwrap().is_off_day);
    }

    #[test]
    fn original_schema_is_migrated_without_data_loss() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE holidays(date TEXT PRIMARY KEY,name TEXT NOT NULL,is_off_day INTEGER NOT NULL,year INTEGER NOT NULL); INSERT INTO holidays VALUES('2026-01-01','元旦',1,2026);").unwrap();
        let store = Store::from_connection(connection).unwrap();
        assert_eq!(
            store.holiday(date("2026-01-01")).unwrap().unwrap().name,
            "元旦"
        );
        assert!(store.sync_status(2026).unwrap().is_some());
    }

    #[test]
    fn backup_includes_committed_wal_and_restore_validates_before_replacing() {
        let suffix = format!(
            "bizhi-core-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        );
        let directory = std::env::temp_dir().join(suffix);
        std::fs::create_dir_all(&directory).unwrap();
        let mut store = Store::open(&directory.join("live.db")).unwrap();
        let day = date("2026-12-07");
        store.set_note(day, "已提交的WAL数据").unwrap();
        store.backup_to(&directory.join("backup.db")).unwrap();
        store.set_note(day, "新内容").unwrap();
        store.restore_from(&directory.join("backup.db")).unwrap();
        assert_eq!(store.day(day).unwrap().note, "已提交的WAL数据");
        std::fs::write(directory.join("invalid.db"), b"not sqlite").unwrap();
        assert!(store.restore_from(&directory.join("invalid.db")).is_err());
        assert_eq!(store.day(day).unwrap().note, "已提交的WAL数据");
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
