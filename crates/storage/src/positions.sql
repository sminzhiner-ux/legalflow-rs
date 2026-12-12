CREATE TABLE positions (
    hearing TEXT NOT NULL REFERENCES hearings(key),
    position INTEGER NOT NULL CHECK (position > 0),
    report_id INTEGER NOT NULL REFERENCES reports(id),
    PRIMARY KEY (hearing, position)
) STRICT;

INSERT INTO positions(hearing, position, report_id)
SELECT hearing, row_number() OVER (PARTITION BY hearing ORDER BY id), id
FROM reports;

PRAGMA user_version = 2;
