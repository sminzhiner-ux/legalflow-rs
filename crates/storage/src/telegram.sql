-- Привязка личного чата и позиция Telegram. Токен и содержимое чата не храним.
-- Версию схемы не поднимаем: таблицы создаются идемпотентно при каждом открытии.
CREATE TABLE IF NOT EXISTS telegram_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    offset INTEGER NOT NULL DEFAULT 0,
    chat_id INTEGER,
    user_id INTEGER,
    subscribed INTEGER NOT NULL DEFAULT 1 CHECK (subscribed IN (0,1))
) STRICT;
INSERT OR IGNORE INTO telegram_state VALUES (1, 0, NULL, NULL, 1);
CREATE TABLE IF NOT EXISTS telegram_seen (
    update_id INTEGER PRIMARY KEY,
    handled_at TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS telegram_pending (
    update_id INTEGER PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('pending','unknown','rejected','done')),
    updated_at TEXT NOT NULL
) STRICT;
