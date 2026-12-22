-- Права учебного владельца не зависят от запроса и очереди.
CREATE TABLE demo_access (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    policy TEXT NOT NULL
) STRICT;
INSERT INTO demo_access VALUES (1, '{"recipient":"owner","confirmed_private_chat":true,"access":true,"subscribed":true,"channel_allowed":true}');

-- NULL вместо текста обозначает задание на сборку первой сводки.
CREATE TABLE notices (
    id INTEGER PRIMARY KEY,
    card TEXT NOT NULL,
    body TEXT,
    pending INTEGER NOT NULL DEFAULT 1 CHECK (pending IN (0,1))
) STRICT;

CREATE TABLE dispatches (
    id INTEGER PRIMARY KEY,
    card TEXT NOT NULL,
    notice INTEGER REFERENCES notices(id),
    recipient TEXT NOT NULL,
    attempted_at TEXT NOT NULL,
    body TEXT NOT NULL,
    outcome TEXT NOT NULL DEFAULT 'unknown' CHECK (outcome IN ('unknown','accepted','rejected'))
) STRICT;

-- В старых попытках один результат сразу для текста и файла.
-- В новых дата в attempts появляется только при начале передачи файла.
CREATE TABLE members (
    attempt INTEGER PRIMARY KEY REFERENCES attempts(id),
    dispatch INTEGER NOT NULL REFERENCES dispatches(id),
    planned TEXT
) STRICT;

CREATE TABLE file_calls (
    id INTEGER PRIMARY KEY,
    attempt INTEGER NOT NULL REFERENCES members(attempt),
    attempted_at TEXT NOT NULL,
    outcome TEXT NOT NULL DEFAULT 'unknown' CHECK (outcome IN ('unknown','accepted','rejected'))
) STRICT;
CREATE INDEX file_history ON file_calls(attempt, id);
CREATE INDEX card_history ON dispatches(card, id);
PRAGMA user_version = 14;
