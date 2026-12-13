CREATE TABLE kad_pauses (
    started TEXT PRIMARY KEY,
    text TEXT NOT NULL,
    resumed TEXT
) STRICT;

CREATE UNIQUE INDEX one_active_pause ON kad_pauses((1)) WHERE resumed IS NULL;
PRAGMA user_version = 8;
