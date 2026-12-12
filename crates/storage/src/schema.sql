CREATE TABLE hearings (
    key TEXT PRIMARY KEY,
    identity TEXT NOT NULL,
    state TEXT NOT NULL,
    position INTEGER NOT NULL CHECK (position > 0)
) STRICT;

CREATE TABLE reports (
    id INTEGER PRIMARY KEY,
    hearing TEXT NOT NULL REFERENCES hearings(key),
    payload TEXT NOT NULL,
    UNIQUE (hearing, payload)
) STRICT;

CREATE TABLE pending (
    report_id INTEGER PRIMARY KEY REFERENCES reports(id)
) STRICT;

PRAGMA application_id = 0x4c464853;
PRAGMA user_version = 1;
