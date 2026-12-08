use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

const MAX_BATCH_DATES: usize = 730;

const SCHEMA_VERSION: i64 = 3;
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
    #[serde(default)]
    pub batch_id: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BatchRuleKind {
    Dates(Vec<NaiveDate>),
    /// ISO weekdays: Monday is 1, Sunday is 7.
    Weekly(Vec<u8>),
    /// Days absent from a month (such as February 31) are skipped.
    Monthly(Vec<u8>),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchTodoRule {
    pub id: i64,
    pub content: String,
    pub kind: BatchRuleKind,
    pub start_date: NaiveDate,
    pub end_date: NaiveDate,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CountdownEvent {
    pub id: i64,
    pub title: String,
    pub target_date: NaiveDate,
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
    pub schedule_override: Option<bool>,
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
            "数据库版本较新，请使用新版 DeskWeave 打开"
        );
        let old_partitions = self.has_column("partitions", "id")?;
        let needs_hidden = old_partitions && !self.has_column("partitions", "hidden")?;
        let old_holidays =
            self.has_column("holidays", "year")? && !self.has_column("holidays", "source_year")?;
        let needs_batch_id = self.has_column("calendar_memos", "id")?
            && !self.has_column("calendar_memos", "batch_id")?;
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
        if needs_batch_id {
            transaction.execute_batch(
                "ALTER TABLE calendar_memos ADD COLUMN batch_id INTEGER REFERENCES batch_todo_rules(id) ON DELETE SET NULL;",
            )?;
        }
        transaction.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_calendar_memos_batch ON calendar_memos(batch_id);",
        )?;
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
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute("DELETE FROM partitions WHERE id=?1", [id])?;
        transaction.execute(
            "DELETE FROM app_state WHERE key=?1",
            [partition_custom_sort_key(id)],
        )?;
        transaction.commit()?;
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
        transaction.execute(
            "INSERT INTO app_state(key,value) VALUES(?1,'1') ON CONFLICT(key) DO UPDATE SET value='1'",
            [partition_custom_sort_key(partition_id)],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn is_partition_custom_sorted(&self, partition_id: i64) -> Result<bool> {
        Ok(self
            .get_state(&partition_custom_sort_key(partition_id))?
            .as_deref()
            == Some("1"))
    }

    pub fn set_partition_custom_sorted(&self, partition_id: i64, custom: bool) -> Result<()> {
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM partitions WHERE id=?1)",
            [partition_id],
            |row| row.get(0),
        )?;
        ensure!(exists, "分区不存在");
        self.set_state(
            &partition_custom_sort_key(partition_id),
            if custom { "1" } else { "0" },
        )
    }

    /// Removes database references only, never any referenced filesystem entries.
    pub fn delete_items_by_paths(&self, partition_id: i64, paths: &[String]) -> Result<usize> {
        ensure!(
            paths
                .iter()
                .all(|path| !path.is_empty() && !path.contains('\0')),
            "条目路径无效"
        );
        let transaction = self.connection.unchecked_transaction()?;
        let mut deleted = 0;
        for path in paths.iter().collect::<BTreeSet<_>>() {
            deleted += transaction.execute(
                "DELETE FROM partition_items WHERE partition_id=?1 AND file_path=?2",
                params![partition_id, path],
            )?;
        }
        transaction.commit()?;
        Ok(deleted)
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
        let mut query = self.connection.prepare("SELECT id,content,is_done,sort_order,batch_id FROM calendar_memos WHERE date=?1 ORDER BY sort_order,id")?;
        let todos = query
            .query_map([&date_text], |row| {
                Ok(Todo {
                    id: row.get(0)?,
                    date,
                    content: row.get(1)?,
                    is_done: row.get(2)?,
                    sort_order: row.get(3)?,
                    batch_id: row.get(4)?,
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
        validate_todo_content(content)?;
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
            batch_id: None,
        })
    }

    pub fn update_todo(&self, todo: &Todo) -> Result<()> {
        validate_todo_content(&todo.content)?;
        let count = self.connection.execute("UPDATE calendar_memos SET date=?2,content=?3,is_done=?4,sort_order=?5,batch_id=?6,updated_at=datetime('now') WHERE id=?1", params![todo.id,todo.date.to_string(),todo.content,todo.is_done,todo.sort_order,todo.batch_id])?;
        ensure!(count == 1, "待办不存在");
        Ok(())
    }

    pub fn delete_todo(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM calendar_memos WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn countdown_events(&self) -> Result<Vec<CountdownEvent>> {
        let mut query = self.connection.prepare(
            "SELECT id,title,target_date,sort_order FROM countdown_events ORDER BY sort_order,id",
        )?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i32>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, title, target_date, sort_order)| {
                Ok(CountdownEvent {
                    id,
                    title,
                    target_date: parse_date(&target_date)?,
                    sort_order,
                })
            })
            .collect()
    }

    pub fn add_countdown(&self, title: &str, target_date: NaiveDate) -> Result<CountdownEvent> {
        validate_countdown_title(title)?;
        let sort_order: i32 = self.connection.query_row(
            "SELECT COALESCE(MAX(sort_order)+1,0) FROM countdown_events",
            [],
            |row| row.get(0),
        )?;
        let title = title.trim().to_owned();
        self.connection.execute(
            "INSERT INTO countdown_events(title,target_date,sort_order) VALUES(?1,?2,?3)",
            params![title, target_date.to_string(), sort_order],
        )?;
        Ok(CountdownEvent {
            id: self.connection.last_insert_rowid(),
            title,
            target_date,
            sort_order,
        })
    }

    pub fn update_countdown(&self, event: &CountdownEvent) -> Result<()> {
        validate_countdown_title(&event.title)?;
        let changed = self.connection.execute(
            "UPDATE countdown_events SET title=?2,target_date=?3,sort_order=?4 WHERE id=?1",
            params![
                event.id,
                event.title.trim(),
                event.target_date.to_string(),
                event.sort_order
            ],
        )?;
        ensure!(changed == 1, "倒计时不存在");
        Ok(())
    }

    pub fn delete_countdown(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM countdown_events WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn batch_todo_rules(&self) -> Result<Vec<BatchTodoRule>> {
        let mut query = self.connection.prepare(
            "SELECT id,content,kind_json,start_date,end_date FROM batch_todo_rules ORDER BY id",
        )?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, content, kind, start, end)| {
                Ok(BatchTodoRule {
                    id,
                    content,
                    kind: serde_json::from_str(&kind).context("批量待办规则无效")?,
                    start_date: parse_date(&start)?,
                    end_date: parse_date(&end)?,
                })
            })
            .collect()
    }

    pub fn batch_todo_rule(&self, id: i64) -> Result<Option<BatchTodoRule>> {
        Ok(self
            .batch_todo_rules()?
            .into_iter()
            .find(|rule| rule.id == id))
    }

    /// Replace only unfinished generated instances. Completed history (including content) is immutable here.
    /// Returns the saved rule and the number of newly generated unfinished instances.
    pub fn save_batch_todo_rule(
        &self,
        id: Option<i64>,
        content: &str,
        kind: &BatchRuleKind,
        start_date: NaiveDate,
        end_date: NaiveDate,
    ) -> Result<(BatchTodoRule, usize)> {
        validate_todo_content(content)?;
        let kind = normalize_batch_kind(kind)?;
        let dates = expand_batch_dates(&kind, start_date, end_date)?;
        let transaction = self.connection.unchecked_transaction()?;
        let id = if let Some(id) = id {
            let changed = transaction.execute(
                "UPDATE batch_todo_rules SET content=?2,kind_json=?3,start_date=?4,end_date=?5,updated_at=datetime('now') WHERE id=?1",
                params![id, content, serde_json::to_string(&kind)?, start_date.to_string(), end_date.to_string()],
            )?;
            ensure!(changed == 1, "批量待办规则不存在");
            transaction.execute(
                "DELETE FROM calendar_memos WHERE batch_id=?1 AND is_done=0",
                [id],
            )?;
            transaction.execute(
                "UPDATE calendar_memos SET batch_id=NULL WHERE batch_id=?1 AND is_done=1",
                [id],
            )?;
            id
        } else {
            transaction.execute(
                "INSERT INTO batch_todo_rules(content,kind_json,start_date,end_date) VALUES(?1,?2,?3,?4)",
                params![content, serde_json::to_string(&kind)?, start_date.to_string(), end_date.to_string()],
            )?;
            transaction.last_insert_rowid()
        };
        let mut generated = 0;
        for date in dates {
            let date = date.to_string();
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM calendar_memos WHERE date=?1 AND content=?2)",
                params![date, content],
                |row| row.get(0),
            )?;
            if exists {
                continue;
            }
            transaction.execute(
                "INSERT INTO calendar_memos(date,content,sort_order,batch_id) VALUES(?1,?2,(SELECT COALESCE(MAX(sort_order)+1,0) FROM calendar_memos WHERE date=?1),?3)",
                params![date, content, id],
            )?;
            generated += 1;
        }
        transaction.commit()?;
        Ok((
            BatchTodoRule {
                id,
                content: content.into(),
                kind,
                start_date,
                end_date,
            },
            generated,
        ))
    }

    /// Removing a rule never removes completed instances. Kept instances become independent todos.
    pub fn delete_batch_todo_rule(&self, id: i64, delete_unfinished_todos: bool) -> Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        if delete_unfinished_todos {
            transaction.execute(
                "DELETE FROM calendar_memos WHERE batch_id=?1 AND is_done=0",
                [id],
            )?;
        }
        // Explicit detachment also protects databases migrated from older schemas.
        transaction.execute(
            "UPDATE calendar_memos SET batch_id=NULL WHERE batch_id=?1",
            [id],
        )?;
        transaction.execute("DELETE FROM batch_todo_rules WHERE id=?1", [id])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn schedule_overrides_in_range(
        &self,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<BTreeMap<NaiveDate, bool>> {
        ensure!(start <= end, "日期范围无效");
        let mut query = self.connection.prepare(
            "SELECT date,is_off_day FROM schedule_overrides WHERE date BETWEEN ?1 AND ?2 ORDER BY date",
        )?;
        let rows = query
            .query_map(params![start.to_string(), end.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(date, is_off)| Ok((parse_date(&date)?, is_off)))
            .collect()
    }

    pub fn set_schedule_override(&self, date: NaiveDate, is_off_day: Option<bool>) -> Result<()> {
        if let Some(is_off_day) = is_off_day {
            self.connection.execute(
                "INSERT INTO schedule_overrides(date,is_off_day) VALUES(?1,?2) ON CONFLICT(date) DO UPDATE SET is_off_day=excluded.is_off_day",
                params![date.to_string(), is_off_day],
            )?;
        } else {
            self.connection.execute(
                "DELETE FROM schedule_overrides WHERE date=?1",
                [date.to_string()],
            )?;
        }
        Ok(())
    }

    pub fn clear_month_schedule_overrides(&self, year: i32, month: u32) -> Result<()> {
        let first = NaiveDate::from_ymd_opt(year, month, 1).context("月份无效")?;
        let next = first
            .checked_add_months(chrono::Months::new(1))
            .context("月份超出支持范围")?;
        self.connection.execute(
            "DELETE FROM schedule_overrides WHERE date>=?1 AND date<?2",
            params![first.to_string(), next.to_string()],
        )?;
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

    /// Five range queries avoid one database request per visible calendar cell.
    pub fn day_summaries(
        &self,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<BTreeMap<NaiveDate, DaySummary>> {
        ensure!(start <= end, "日期范围无效");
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
        for (date, is_off_day) in self.schedule_overrides_in_range(start, end)? {
            result.entry(date).or_default().schedule_override = Some(is_off_day);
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

    /// Resume the legacy cache-path rewrite after a directory migration.
    pub fn rewrite_state_path_prefix(
        &self,
        key: &str,
        old_root: &Path,
        new_root: &Path,
    ) -> Result<bool> {
        if let Some(value) = self.get_state(key)?
            && let Some(updated) = crate::replace_path_prefix(Path::new(&value), old_root, new_root)
        {
            self.set_state(key, &updated.to_string_lossy())?;
            return Ok(true);
        }
        Ok(false)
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
            ensure!(exists, "不是 DeskWeave 数据备份：缺少 {table}");
        }
        if version >= 3 {
            for table in ["batch_todo_rules", "countdown_events", "schedule_overrides"] {
                let exists: bool = imported.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    [table],
                    |row| row.get(0),
                )?;
                ensure!(exists, "不是完整的 DeskWeave v3 数据备份：缺少 {table}");
            }
            let mut columns = imported.prepare("PRAGMA table_info(calendar_memos)")?;
            let names = columns
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(
                names.iter().any(|name| name == "batch_id"),
                "不是完整的 DeskWeave v3 数据备份：缺少 batch_id"
            );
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
        let mut batch_references = self
            .connection
            .prepare("PRAGMA foreign_key_list(calendar_memos)")?;
        let references = batch_references
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(
            references.iter().any(|(table, from, to, on_delete)| {
                table == "batch_todo_rules"
                    && from == "batch_id"
                    && to == "id"
                    && on_delete == "SET NULL"
            }),
            "备份中的批量待办外键结构无效"
        );
        let mut foreign_keys = self.connection.prepare("PRAGMA foreign_key_check")?;
        ensure!(
            foreign_keys.query([])?.next()?.is_none(),
            "备份存在无效的分区、节假日或批量待办引用"
        );
        for table in [
            "calendar_memos",
            "calendar_notes",
            "calendar_colors",
            "holidays",
            "schedule_overrides",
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
        let invalid: i64 = self.connection.query_row(
            "SELECT (SELECT COUNT(*) FROM calendar_memos WHERE is_done NOT IN(0,1))
                +(SELECT COUNT(*) FROM holidays WHERE is_off_day NOT IN(0,1))
                +(SELECT COUNT(*) FROM schedule_overrides WHERE is_off_day NOT IN(0,1))
                +(SELECT COUNT(*) FROM partitions WHERE collapsed NOT IN(0,1) OR hidden NOT IN(0,1))",
            [], |row| row.get(0),
        )?;
        ensure!(invalid == 0, "备份中存在无效的布尔值");
        let orphaned: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM calendar_memos memo LEFT JOIN batch_todo_rules rule ON memo.batch_id=rule.id WHERE memo.batch_id IS NOT NULL AND rule.id IS NULL",
            [], |row| row.get(0),
        )?;
        ensure!(orphaned == 0, "备份中存在无效的批量待办引用");
        for event in self.countdown_events()? {
            validate_countdown_title(&event.title)?;
        }
        for rule in self.batch_todo_rules()? {
            validate_todo_content(&rule.content)?;
            expand_batch_dates(&rule.kind, rule.start_date, rule.end_date)?;
        }
        let mut statement = self
            .connection
            .prepare("SELECT content FROM calendar_memos")?;
        for row in statement.query_map([], |row| row.get::<_, String>(0))? {
            validate_todo_content(&row?)?;
        }
        Ok(())
    }
}

fn partition_custom_sort_key(partition_id: i64) -> String {
    format!("partition_custom_sort:{partition_id}")
}

fn validate_todo_content(content: &str) -> Result<()> {
    ensure!(
        !content.trim().is_empty() && content.len() <= 65536 && !content.contains('\0'),
        "待办内容为空、包含空字符或过长"
    );
    Ok(())
}

fn validate_countdown_title(title: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.chars().count() <= 500 && !title.contains('\0'),
        "倒计时名称需要 1 到 500 个字符，且不能包含空字符"
    );
    Ok(())
}

fn normalize_batch_kind(kind: &BatchRuleKind) -> Result<BatchRuleKind> {
    Ok(match kind {
        BatchRuleKind::Dates(dates) => {
            ensure!(!dates.is_empty(), "请选择至少一个日期");
            BatchRuleKind::Dates(
                dates
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            )
        }
        BatchRuleKind::Weekly(days) => {
            ensure!(
                !days.is_empty() && days.iter().all(|day| (1..=7).contains(day)),
                "每周规则需要选择 1 到 7 的星期"
            );
            BatchRuleKind::Weekly(
                days.iter()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            )
        }
        BatchRuleKind::Monthly(days) => {
            ensure!(
                !days.is_empty() && days.iter().all(|day| (1..=31).contains(day)),
                "每月规则需要选择 1 到 31 的日期"
            );
            BatchRuleKind::Monthly(
                days.iter()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            )
        }
    })
}

/// Expand inclusively, returning distinct chronological dates, with at most 730 instances.
/// Invalid calendar days in monthly rules are naturally skipped, never moved to another date.
pub fn expand_batch_dates(
    kind: &BatchRuleKind,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<Vec<NaiveDate>> {
    ensure!(start <= end, "批量待办起始日期不能晚于结束日期");
    let kind = normalize_batch_kind(kind)?;
    if let BatchRuleKind::Dates(dates) = kind {
        ensure!(
            dates.len() <= MAX_BATCH_DATES,
            "每条批量规则最多生成 730 个待办"
        );
        ensure!(
            dates.iter().all(|date| (start..=end).contains(date)),
            "指定日期超出批量规则范围"
        );
        return Ok(dates);
    }
    let mut dates = Vec::new();
    let mut date = start;
    loop {
        let matches = match &kind {
            BatchRuleKind::Weekly(days) => {
                days.contains(&(date.weekday().number_from_monday() as u8))
            }
            BatchRuleKind::Monthly(days) => days.contains(&(date.day() as u8)),
            BatchRuleKind::Dates(_) => unreachable!(),
        };
        if matches {
            ensure!(
                dates.len() < MAX_BATCH_DATES,
                "每条批量规则最多生成 730 个待办"
            );
            dates.push(date);
        }
        if date == end {
            break;
        }
        date = date.succ_opt().context("批量待办日期超出支持范围")?;
    }
    Ok(dates)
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

    #[test]
    fn cache_state_prefix_rewrite_is_resumable_and_keeps_external_paths() {
        let store = Store::open_memory().unwrap();
        let old = Path::new(r"C:\Users\Demo\bizhi");
        let new = Path::new(r"C:\Users\Demo\DeskWeave");
        store
            .set_state(
                "bing_current_path",
                r"c:/users/demo/bizhi/wallpapers/bing/demo.jpg",
            )
            .unwrap();
        assert!(
            store
                .rewrite_state_path_prefix("bing_current_path", old, new)
                .unwrap()
        );
        assert_eq!(
            std::path::PathBuf::from(store.get_state("bing_current_path").unwrap().unwrap()),
            new.join(r"wallpapers/bing/demo.jpg")
        );
        assert!(
            !store
                .rewrite_state_path_prefix("bing_current_path", old, new)
                .unwrap()
        );
        store
            .set_state("bing_current_path", r"D:\Pictures\image.jpg")
            .unwrap();
        assert!(
            !store
                .rewrite_state_path_prefix("bing_current_path", old, new)
                .unwrap()
        );
        assert_eq!(
            store.get_state("bing_current_path").unwrap().as_deref(),
            Some(r"D:\Pictures\image.jpg")
        );
        assert!(!store.rewrite_state_path_prefix("unset", old, new).unwrap());
    }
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
    fn countdown_crud_keeps_order_and_validates_titles() {
        let store = Store::open_memory().unwrap();
        let first = store
            .add_countdown("  项目截止  ", date("2026-12-31"))
            .unwrap();
        let mut second = store.add_countdown("纪念日", date("2025-01-01")).unwrap();
        assert_eq!(first.title, "项目截止");
        assert_eq!((first.sort_order, second.sort_order), (0, 1));
        second.sort_order = -1;
        second.title = "新的名称".into();
        second.target_date = date("2027-01-01");
        store.update_countdown(&second).unwrap();
        assert_eq!(
            store.countdown_events().unwrap(),
            vec![second.clone(), first.clone()]
        );
        store.delete_countdown(second.id).unwrap();
        assert_eq!(store.countdown_events().unwrap(), vec![first]);
        assert!(store.update_countdown(&second).is_err());
        for title in [
            "".to_owned(),
            "  \t".to_owned(),
            "x".repeat(501),
            "a\0b".to_owned(),
        ] {
            assert!(store.add_countdown(&title, date("2026-01-01")).is_err());
        }
        assert!(
            store
                .add_countdown(&"纪".repeat(500), date("2026-01-01"))
                .is_ok()
        );
    }

    #[test]
    fn batch_expansion_is_sorted_inclusive_and_skips_missing_month_days() {
        let jan30 = date("2024-01-30");
        let mar31 = date("2024-03-31");
        assert_eq!(
            expand_batch_dates(
                &BatchRuleKind::Dates(vec![mar31, jan30, jan30]),
                jan30,
                mar31
            )
            .unwrap(),
            vec![jan30, mar31]
        );
        assert_eq!(
            expand_batch_dates(&BatchRuleKind::Monthly(vec![31, 30, 29, 31]), jan30, mar31)
                .unwrap(),
            [
                "2024-01-30",
                "2024-01-31",
                "2024-02-29",
                "2024-03-29",
                "2024-03-30",
                "2024-03-31"
            ]
            .map(date)
        );
        assert_eq!(
            expand_batch_dates(
                &BatchRuleKind::Monthly(vec![31]),
                date("2026-02-01"),
                date("2026-02-28")
            )
            .unwrap(),
            Vec::<NaiveDate>::new()
        );
        assert_eq!(
            expand_batch_dates(
                &BatchRuleKind::Weekly(vec![7, 1, 1]),
                date("2025-12-28"),
                date("2026-01-05")
            )
            .unwrap(),
            ["2025-12-28", "2025-12-29", "2026-01-04", "2026-01-05"].map(date)
        );
        assert!(
            expand_batch_dates(
                &BatchRuleKind::Dates(vec![jan30]),
                date("2024-02-01"),
                mar31
            )
            .is_err()
        );
        assert!(expand_batch_dates(&BatchRuleKind::Dates(vec![]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Weekly(vec![]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Weekly(vec![0]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Weekly(vec![8]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Monthly(vec![]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Monthly(vec![32]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Monthly(vec![0]), jan30, mar31).is_err());
        assert!(expand_batch_dates(&BatchRuleKind::Weekly(vec![1]), mar31, jan30).is_err());
        let all_days = BatchRuleKind::Weekly((1..=7).collect());
        assert_eq!(
            expand_batch_dates(&all_days, jan30, jan30 + chrono::Duration::days(729))
                .unwrap()
                .len(),
            730
        );
        assert!(expand_batch_dates(&all_days, jan30, jan30 + chrono::Duration::days(730)).is_err());
        let too_many = (0..731)
            .map(|day| jan30 + chrono::Duration::days(day))
            .collect();
        assert!(
            expand_batch_dates(
                &BatchRuleKind::Dates(too_many),
                jan30,
                jan30 + chrono::Duration::days(730)
            )
            .is_err()
        );
        // A huge but otherwise valid range fails at the instance cap instead of scanning it all.
        assert!(
            expand_batch_dates(
                &BatchRuleKind::Monthly(vec![31]),
                NaiveDate::MIN,
                NaiveDate::MAX
            )
            .is_err()
        );
    }

    #[test]
    fn batch_rule_updates_preserve_completed_history_and_skip_all_duplicate_todos() {
        let store = Store::open_memory().unwrap();
        let first = date("2026-12-01");
        let second = date("2026-12-02");
        let third = date("2026-12-03");
        let manual = store.add_todo(first, "例行检查").unwrap();
        let dates = BatchRuleKind::Dates(vec![third, second, first, third]);
        let (rule, generated) = store
            .save_batch_todo_rule(None, "例行检查", &dates, first, third)
            .unwrap();
        assert_eq!(generated, 2);
        assert_eq!(rule.kind, BatchRuleKind::Dates(vec![first, second, third]));
        assert_eq!(store.batch_todo_rule(rule.id).unwrap(), Some(rule.clone()));
        let mut done = store.day(second).unwrap().todos.remove(0);
        assert_eq!(done.batch_id, Some(rule.id));
        done.is_done = true;
        store.update_todo(&done).unwrap();
        let (_, regenerated) = store
            .save_batch_todo_rule(Some(rule.id), "例行检查", &dates, first, third)
            .unwrap();
        assert_eq!(regenerated, 1);
        let historical = store.day(second).unwrap().todos.remove(0);
        assert_eq!(historical.id, done.id);
        assert!(historical.is_done);
        assert_eq!(historical.batch_id, None);
        assert_eq!(store.day(first).unwrap().todos[0].id, manual.id);
        let (_, changed) = store
            .save_batch_todo_rule(Some(rule.id), "新的内容", &dates, first, third)
            .unwrap();
        assert_eq!(changed, 3);
        assert_eq!(
            store
                .day(second)
                .unwrap()
                .todos
                .iter()
                .filter(|todo| todo.is_done)
                .count(),
            1
        );
        assert_eq!(store.day(second).unwrap().todos[0].content, "例行检查");
        store.delete_batch_todo_rule(rule.id, true).unwrap();
        assert!(store.batch_todo_rules().unwrap().is_empty());
        assert_eq!(store.day(first).unwrap().todos.len(), 1);
        assert_eq!(store.day(second).unwrap().todos.len(), 1);
        assert!(store.day(third).unwrap().todos.is_empty());
        assert_eq!(
            store.day_summaries(first, third).unwrap()[&second].completed_todos,
            1
        );
    }

    #[test]
    fn batch_rule_delete_keep_detaches_and_invalid_edits_are_atomic() {
        let store = Store::open_memory().unwrap();
        let day = date("2026-12-07");
        let (rule, count) = store
            .save_batch_todo_rule(None, "任务", &BatchRuleKind::Weekly(vec![1]), day, day)
            .unwrap();
        assert_eq!(count, 1);
        for (content, kind, start, end) in [
            ("", BatchRuleKind::Weekly(vec![1]), day, day),
            ("任务", BatchRuleKind::Weekly(vec![9]), day, day),
            (
                "任务",
                BatchRuleKind::Weekly(vec![1]),
                day,
                day.pred_opt().unwrap(),
            ),
        ] {
            assert!(
                store
                    .save_batch_todo_rule(Some(rule.id), content, &kind, start, end)
                    .is_err()
            );
            assert_eq!(store.batch_todo_rule(rule.id).unwrap(), Some(rule.clone()));
            assert_eq!(store.day(day).unwrap().todos.len(), 1);
        }
        assert!(
            store
                .save_batch_todo_rule(
                    Some(999),
                    "任务",
                    &BatchRuleKind::Dates(vec![day]),
                    day,
                    day
                )
                .is_err()
        );
        let mut bad_todo = store.day(day).unwrap().todos.remove(0);
        bad_todo.batch_id = Some(999);
        assert!(store.update_todo(&bad_todo).is_err());
        store.delete_batch_todo_rule(rule.id, false).unwrap();
        let todo = store.day(day).unwrap().todos.remove(0);
        assert_eq!(todo.batch_id, None);
        assert!(!todo.is_done);
        assert!(store.batch_todo_rules().unwrap().is_empty());
    }

    #[test]
    fn schedule_overrides_range_summary_and_month_clear_are_isolated() {
        let store = Store::open_memory().unwrap();
        let before = date("2023-12-31");
        let january = date("2024-01-01");
        let leap = date("2024-02-29");
        let after = date("2024-03-01");
        for (day, value) in [
            (before, false),
            (january, true),
            (leap, false),
            (after, true),
        ] {
            store.set_schedule_override(day, Some(value)).unwrap();
        }
        let range = store.schedule_overrides_in_range(january, leap).unwrap();
        assert_eq!(range, BTreeMap::from([(january, true), (leap, false)]));
        let summaries = store.day_summaries(january, leap).unwrap();
        assert_eq!(summaries[&january].schedule_override, Some(true));
        assert_eq!(summaries[&leap].schedule_override, Some(false));
        store.set_schedule_override(january, Some(false)).unwrap();
        assert_eq!(
            store.day_summaries(january, january).unwrap()[&january].schedule_override,
            Some(false)
        );
        store.clear_month_schedule_overrides(2024, 2).unwrap();
        assert_eq!(
            store.schedule_overrides_in_range(before, after).unwrap(),
            BTreeMap::from([(before, false), (january, false), (after, true)])
        );
        store.set_schedule_override(january, None).unwrap();
        assert!(store.day_summaries(january, leap).unwrap().is_empty());
        assert!(store.clear_month_schedule_overrides(2024, 0).is_err());
        assert!(store.clear_month_schedule_overrides(2024, 13).is_err());
        assert!(store.schedule_overrides_in_range(after, before).is_err());
        assert!(store.day_summaries(after, before).is_err());
    }

    #[test]
    fn partition_custom_sort_and_path_deletion_are_scoped_and_persisted() {
        let store = Store::open_memory().unwrap();
        let a = store
            .add_partition("A", PartitionKind::Virtual, None)
            .unwrap();
        let b = store
            .add_partition("B", PartitionKind::Virtual, None)
            .unwrap();
        assert!(!store.is_partition_custom_sorted(a.id).unwrap());
        store.add_item(a.id, "C:\\reference.txt", None).unwrap();
        store.add_item(b.id, "C:\\reference.txt", None).unwrap();
        store.add_item(a.id, "C:\\other.txt", None).unwrap();
        let duplicate_order = vec![("same".into(), "a".into()), ("same".into(), "b".into())];
        assert!(store.reorder_items(a.id, &duplicate_order).is_err());
        assert!(!store.is_partition_custom_sorted(a.id).unwrap());
        store
            .reorder_items(a.id, &[("C:\\other.txt".into(), "Other".into())])
            .unwrap();
        assert!(store.is_partition_custom_sorted(a.id).unwrap());
        assert!(!store.is_partition_custom_sorted(b.id).unwrap());
        store.set_partition_custom_sorted(a.id, false).unwrap();
        assert!(!store.is_partition_custom_sorted(a.id).unwrap());
        assert!(store.set_partition_custom_sorted(999, true).is_err());
        assert_eq!(
            store
                .delete_items_by_paths(
                    a.id,
                    &[
                        "C:\\reference.txt".into(),
                        "C:\\reference.txt".into(),
                        "missing".into()
                    ]
                )
                .unwrap(),
            1
        );
        assert_eq!(store.items(a.id).unwrap().len(), 1);
        assert_eq!(store.items(b.id).unwrap().len(), 1);
        assert_eq!(store.delete_items_by_paths(a.id, &[]).unwrap(), 0);
        assert!(store.delete_items_by_paths(a.id, &["".into()]).is_err());
        store.set_partition_custom_sorted(a.id, true).unwrap();
        store.delete_partition(a.id).unwrap();
        assert!(!store.is_partition_custom_sorted(a.id).unwrap());
        assert_eq!(store.items(b.id).unwrap().len(), 1);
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
    fn v2_migration_preserves_all_data_and_adds_nullable_set_null_batch_reference() {
        let connection = Connection::open_in_memory().unwrap();
        let old_schema = SCHEMA.replace("\r\n", "\n").replace(
            "    batch_id INTEGER REFERENCES batch_todo_rules(id) ON DELETE SET NULL,\n",
            "",
        );
        connection.execute_batch(&old_schema).unwrap();
        connection.execute_batch(
            "DROP TABLE batch_todo_rules; DROP TABLE countdown_events; DROP TABLE schedule_overrides;
             PRAGMA user_version=2;
             INSERT INTO partitions(id,title,kind) VALUES(1,'旧分组','virtual');
             INSERT INTO partition_items(partition_id,file_path) VALUES(1,'C:\\existing.txt');
             INSERT INTO calendar_memos(id,date,content,is_done) VALUES(7,'2026-12-07','旧待办',1);
             INSERT INTO calendar_notes(date,content) VALUES('2026-12-07','旧笔记');
             INSERT INTO calendar_colors(date,color_hex) VALUES('2026-12-07','#123456');
             INSERT INTO holiday_sources(year,status) VALUES(2026,'ready');
             INSERT INTO holidays(source_year,date,name,is_off_day) VALUES(2026,'2026-12-07','旧节假日',1);",
        ).unwrap();
        let mut store = Store::from_connection(connection).unwrap();
        let day = date("2026-12-07");
        let data = store.day(day).unwrap();
        assert_eq!(data.note, "旧笔记");
        assert_eq!(data.color.as_deref(), Some("#123456"));
        assert_eq!(data.holiday.unwrap().name, "旧节假日");
        assert_eq!(data.todos[0].id, 7);
        assert!(data.todos[0].is_done);
        assert_eq!(data.todos[0].batch_id, None);
        assert_eq!(store.partitions().unwrap()[0].title, "旧分组");
        assert_eq!(
            store.all_items().unwrap()[0].parsing_name,
            "C:\\existing.txt"
        );
        assert_eq!(
            store
                .connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            3
        );
        let mut foreign_keys = store
            .connection
            .prepare("PRAGMA foreign_key_list(calendar_memos)")
            .unwrap();
        let references = foreign_keys
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(references.contains(&(
            "batch_todo_rules".into(),
            "batch_id".into(),
            "SET NULL".into()
        )));
        drop(foreign_keys);
        let (rule, _) = store
            .save_batch_todo_rule(None, "新批量", &BatchRuleKind::Dates(vec![day]), day, day)
            .unwrap();
        // The actual migrated FK, not just Store deletion code, protects completed history.
        store
            .connection
            .execute("DELETE FROM batch_todo_rules WHERE id=?1", [rule.id])
            .unwrap();
        assert!(
            store
                .day(day)
                .unwrap()
                .todos
                .iter()
                .all(|todo| todo.batch_id.is_none())
        );
        store.migrate().unwrap();
        assert_eq!(store.day(day).unwrap().todos.len(), 2);
        store.validate_import().unwrap();
    }

    #[test]
    fn backup_roundtrip_includes_countdowns_batches_schedule_and_custom_order() {
        let directory = std::env::temp_dir().join(format!(
            "deskweave-v3-backup-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let mut store = Store::open(&directory.join("live.db")).unwrap();
        let day = date("2026-12-07");
        let partition = store
            .add_partition("排序", PartitionKind::Virtual, None)
            .unwrap();
        store
            .reorder_items(
                partition.id,
                &[("C:\\reference.txt".into(), "Reference".into())],
            )
            .unwrap();
        let countdown = store.add_countdown("发布", date("2026-12-31")).unwrap();
        let (rule, _) = store
            .save_batch_todo_rule(None, "检查", &BatchRuleKind::Dates(vec![day]), day, day)
            .unwrap();
        store.set_schedule_override(day, Some(false)).unwrap();
        let backup = directory.join("backup.db");
        store.backup_to(&backup).unwrap();
        store.delete_countdown(countdown.id).unwrap();
        store.delete_batch_todo_rule(rule.id, true).unwrap();
        store.set_schedule_override(day, None).unwrap();
        store
            .set_partition_custom_sorted(partition.id, false)
            .unwrap();
        store.restore_from(&backup).unwrap();
        assert_eq!(store.countdown_events().unwrap(), vec![countdown]);
        assert_eq!(store.batch_todo_rules().unwrap(), vec![rule.clone()]);
        assert_eq!(store.day(day).unwrap().todos[0].batch_id, Some(rule.id));
        assert!(!store.schedule_overrides_in_range(day, day).unwrap()[&day]);
        assert!(store.is_partition_custom_sorted(partition.id).unwrap());
        assert_eq!(store.items(partition.id).unwrap().len(), 1);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn malformed_v3_backups_never_replace_live_data() {
        let directory = std::env::temp_dir().join(format!(
            "deskweave-v3-invalid-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let mut store = Store::open(&directory.join("live.db")).unwrap();
        let day = date("2026-12-07");
        store.set_note(day, "必须保留").unwrap();
        store.add_countdown("发布", day).unwrap();
        store
            .save_batch_todo_rule(None, "检查", &BatchRuleKind::Dates(vec![day]), day, day)
            .unwrap();
        store.set_schedule_override(day, Some(true)).unwrap();
        for (index, sql) in [
            "UPDATE countdown_events SET title=' '",
            "UPDATE countdown_events SET target_date='2026-2-1'",
            "UPDATE batch_todo_rules SET kind_json='not JSON'",
            "UPDATE batch_todo_rules SET kind_json='{\"Weekly\":[9]}'",
            "UPDATE batch_todo_rules SET content=''",
            "UPDATE batch_todo_rules SET end_date='2026-01-01'",
            "UPDATE calendar_memos SET batch_id=999",
            "UPDATE calendar_memos SET content=''",
            "UPDATE schedule_overrides SET is_off_day=2",
            "UPDATE schedule_overrides SET date='2026-02-30'",
            "DROP TABLE schedule_overrides",
            "CREATE TABLE corrupt_memos AS SELECT * FROM calendar_memos; DROP TABLE calendar_memos; ALTER TABLE corrupt_memos RENAME TO calendar_memos;",
        ].iter().enumerate() {
            let path = directory.join(format!("invalid-{index}.db"));
            store.backup_to(&path).unwrap();
            let invalid = Connection::open(&path).unwrap();
            invalid.execute_batch("PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON;").unwrap();
            invalid.execute_batch(sql).unwrap();
            drop(invalid);
            assert!(store.restore_from(&path).is_err(), "accepted corrupt backup: {sql}");
            assert_eq!(store.day(day).unwrap().note, "必须保留");
            assert_eq!(store.countdown_events().unwrap()[0].title, "发布");
            assert_eq!(store.batch_todo_rules().unwrap().len(), 1);
            assert_eq!(store.day(day).unwrap().todos[0].content, "检查");
            assert!(store.schedule_overrides_in_range(day, day).unwrap()[&day]);
        }
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn backup_includes_committed_wal_and_restore_validates_before_replacing() {
        let suffix = format!(
            "deskweave-core-{}-{}",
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
