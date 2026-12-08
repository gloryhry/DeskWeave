-- DeskWeave schema v3. Coordinates are logical DIPs relative to the primary work area.
-- Connections also enable foreign_keys, WAL and a bounded busy timeout.
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS partitions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('folder','virtual')),
    target_path TEXT,
    x REAL NOT NULL DEFAULT 0,
    y REAL NOT NULL DEFAULT 0,
    width REAL NOT NULL DEFAULT 260 CHECK (width > 0),
    height REAL NOT NULL DEFAULT 200 CHECK (height > 0),
    opacity REAL NOT NULL DEFAULT 0.72 CHECK (opacity BETWEEN 0 AND 1),
    collapsed INTEGER NOT NULL DEFAULT 0 CHECK (collapsed IN (0,1)),
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0,1)),
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    CHECK (kind != 'folder' OR length(target_path) > 0)
);

-- file_path may also be a Shell parsing name such as ::{CLSID}.
-- These are references. Removing a partition never deletes a referenced file.
CREATE TABLE IF NOT EXISTS partition_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    partition_id INTEGER NOT NULL REFERENCES partitions(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL,
    display_name TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_partition_items_pid ON partition_items(partition_id);

CREATE TABLE IF NOT EXISTS batch_todo_rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    content TEXT NOT NULL,
    kind_json TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS countdown_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    target_date TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS schedule_overrides (
    date TEXT PRIMARY KEY,
    is_off_day INTEGER NOT NULL CHECK (is_off_day IN (0,1))
);

CREATE TABLE IF NOT EXISTS calendar_memos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    date TEXT NOT NULL,
    content TEXT NOT NULL,
    is_done INTEGER NOT NULL DEFAULT 0 CHECK (is_done IN (0,1)),
    batch_id INTEGER REFERENCES batch_todo_rules(id) ON DELETE SET NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_calendar_memos_date ON calendar_memos(date);

CREATE TABLE IF NOT EXISTS calendar_notes (
    date TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS calendar_colors (
    date TEXT PRIMARY KEY,
    color_hex TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- source year is the announcement title year, not date.year().
CREATE TABLE IF NOT EXISTS holiday_sources (
    year INTEGER PRIMARY KEY,
    papers_json TEXT NOT NULL DEFAULT '[]',
    source_url TEXT NOT NULL DEFAULT '',
    etag TEXT,
    content_hash TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'pending',
    last_checked TEXT,
    last_success TEXT,
    last_error TEXT
);
CREATE TABLE IF NOT EXISTS holidays (
    source_year INTEGER NOT NULL REFERENCES holiday_sources(year) ON DELETE CASCADE,
    date TEXT NOT NULL,
    name TEXT NOT NULL,
    is_off_day INTEGER NOT NULL CHECK (is_off_day IN (0,1)),
    PRIMARY KEY(source_year,date)
);
CREATE INDEX IF NOT EXISTS idx_holidays_date ON holidays(date);

CREATE TABLE IF NOT EXISTS app_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
