CREATE TABLE checks (
    hearing TEXT NOT NULL,
    identity TEXT NOT NULL,
    source TEXT NOT NULL,
    progress TEXT NOT NULL,
    PRIMARY KEY (hearing, source)
) STRICT;

CREATE TABLE source_positions (
    hearing TEXT NOT NULL REFERENCES hearings(key),
    source TEXT NOT NULL,
    position INTEGER NOT NULL CHECK (position > 0),
    report_id INTEGER NOT NULL REFERENCES reports(id),
    PRIMARY KEY (hearing, source, position),
    FOREIGN KEY (hearing, source) REFERENCES checks(hearing, source)
) STRICT;

PRAGMA user_version = 5;
