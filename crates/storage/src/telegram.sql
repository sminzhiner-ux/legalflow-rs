CREATE TABLE telegram_bindings (
    chat_id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    bound_at TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0,1)),
    revoked_at TEXT
) STRICT;

CREATE TABLE telegram_updates (
    update_id INTEGER PRIMARY KEY,
    handled_at TEXT NOT NULL
) STRICT;

CREATE TABLE telegram_actions (
    action_key TEXT PRIMARY KEY,
    handled_at TEXT NOT NULL
) STRICT;

PRAGMA user_version = 15;
