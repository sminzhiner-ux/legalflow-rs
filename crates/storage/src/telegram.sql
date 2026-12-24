-- Привязку и права устанавливает доверенный локальный источник, а не чат.
CREATE TABLE telegram_binding (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL DEFAULT 0,
    user_id INTEGER,
    chat_id INTEGER,
    CHECK ((user_id IS NULL) = (chat_id IS NULL))
) STRICT;
INSERT INTO telegram_binding(id) VALUES (1);

CREATE TABLE telegram_case_access (
    card TEXT PRIMARY KEY,
    allowed INTEGER NOT NULL CHECK (allowed IN (0,1)),
    revision INTEGER NOT NULL DEFAULT 1
) STRICT;

CREATE TABLE telegram_dispatch_authorization (
    dispatch INTEGER PRIMARY KEY REFERENCES dispatches(id),
    card TEXT NOT NULL,
    binding_generation INTEGER NOT NULL,
    access_revision INTEGER NOT NULL
) STRICT;

-- Описание действий и номер поколения хранятся на сервере. Данные кнопки
-- являются только случайным ключом и никогда не предоставляют разрешение.
CREATE TABLE telegram_buttons (
    token TEXT PRIMARY KEY,
    generation INTEGER NOT NULL,
    card TEXT NOT NULL,
    action TEXT NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0 CHECK (consumed IN (0,1))
) STRICT;

-- Принятое обновление можно завершить в одной транзакции с изменением дела.
-- Позиция выдаётся только после сохранения всего принятого пакета.
CREATE TABLE telegram_updates (
    update_id INTEGER PRIMARY KEY CHECK (update_id >= 0),
    payload TEXT NOT NULL CHECK (json_valid(payload)),
    completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0,1))
) STRICT;
CREATE TABLE telegram_offset (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    next_id INTEGER NOT NULL CHECK (next_id >= 0)
) STRICT;
INSERT INTO telegram_offset VALUES (1, 0);
PRAGMA user_version = 15;
