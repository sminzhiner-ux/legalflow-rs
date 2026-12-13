CREATE TABLE attempts (
    id INTEGER PRIMARY KEY,
    report_id INTEGER NOT NULL REFERENCES reports(id),
    recipient TEXT NOT NULL,
    attempted_at TEXT NOT NULL,
    summary TEXT NOT NULL,
    calendar_label TEXT,
    outcome TEXT NOT NULL CHECK (outcome IN ('unknown', 'accepted', 'rejected'))
) STRICT;

PRAGMA user_version = 6;
