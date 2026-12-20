-- Tasks plugin schema (self-contained; the plugin owns these tables).
--
-- Dates are local wall-clock text: due_date "YYYY-MM-DD", due_time "HH:MM"
-- (empty = no time), remind_at "YYYY-MM-DDTHH:MM" (empty = no reminder),
-- completed_at "YYYY-MM-DDTHH:MM:SS" (empty = open).
--
-- The Inbox is a virtual list: tasks with list_id = 'inbox' have no row in
-- tasks_lists, so it can never be renamed or deleted.

CREATE TABLE IF NOT EXISTS tasks_lists (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '',
    icon TEXT NOT NULL DEFAULT '',
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_tasks_lists_user ON tasks_lists(user_id, position);

CREATE TABLE IF NOT EXISTS tasks_items (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    list_id TEXT NOT NULL DEFAULT 'inbox',
    title TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    due_date TEXT NOT NULL DEFAULT '',
    due_time TEXT NOT NULL DEFAULT '',
    -- 0 none, 1 low, 2 medium, 3 high
    priority INTEGER NOT NULL DEFAULT 0,
    -- '' (no repeat), 'daily', 'weekly', 'monthly', 'yearly'
    repeat_unit TEXT NOT NULL DEFAULT '',
    repeat_interval INTEGER NOT NULL DEFAULT 1,
    remind_at TEXT NOT NULL DEFAULT '',
    -- Set by the scheduler when the reminder time is reached.
    reminder_fired INTEGER NOT NULL DEFAULT 0,
    -- Set once a desktop has shown the notification.
    reminder_shown INTEGER NOT NULL DEFAULT 0,
    completed_at TEXT NOT NULL DEFAULT '',
    -- The next occurrence created when this repeating task was completed
    -- (removed again by undo).
    spawned_id TEXT NOT NULL DEFAULT '',
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_tasks_items_user_list ON tasks_items(user_id, list_id, position);
CREATE INDEX IF NOT EXISTS idx_tasks_items_user_due ON tasks_items(user_id, due_date);
CREATE INDEX IF NOT EXISTS idx_tasks_items_remind ON tasks_items(reminder_fired, remind_at);

CREATE TABLE IF NOT EXISTS tasks_subtasks (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    title TEXT NOT NULL,
    done INTEGER NOT NULL DEFAULT 0,
    position INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_tasks_subtasks_task ON tasks_subtasks(task_id, position);
