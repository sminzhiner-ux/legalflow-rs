-- Сведения о самом поручении остаются в проверенном PDF внутри карточки.
-- Здесь живут только назначение уведомления и результат передачи каждого файла.
ALTER TABLE notices ADD COLUMN event TEXT;
CREATE TABLE order_notices (
    card TEXT NOT NULL,
    ticket TEXT NOT NULL,
    dispatch INTEGER REFERENCES dispatches(id),
    skipped INTEGER NOT NULL CHECK (skipped IN (0, 1)),
    PRIMARY KEY(card, ticket)
) STRICT;
CREATE TABLE order_calls (
    id INTEGER PRIMARY KEY,
    card TEXT NOT NULL,
    ticket TEXT NOT NULL,
    dispatch INTEGER NOT NULL REFERENCES dispatches(id),
    attempted_at TEXT NOT NULL,
    outcome TEXT NOT NULL DEFAULT 'unknown' CHECK(outcome IN ('unknown','accepted','rejected')),
    FOREIGN KEY(card, ticket) REFERENCES order_notices(card, ticket)
) STRICT;
CREATE INDEX order_history ON order_calls(card, ticket, id);
PRAGMA user_version = 18;
