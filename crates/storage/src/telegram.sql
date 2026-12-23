-- Привязка личного чата и позиции Telegram. Токен и содержимое чата не храним.
CREATE TABLE telegram_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    offset INTEGER NOT NULL DEFAULT 0,
    chat_id INTEGER,
    user_id INTEGER,
    subscribed INTEGER NOT NULL DEFAULT 1 CHECK (subscribed IN (0,1))
) STRICT;
INSERT INTO telegram_state VALUES (1, 0, NULL, NULL, 1);
CREATE TABLE telegram_seen (
    update_id INTEGER PRIMARY KEY,
    handled_at TEXT NOT NULL
) STRICT;
PRAGMA user_version = 15;
