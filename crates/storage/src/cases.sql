CREATE TABLE cases (
    key TEXT PRIMARY KEY,
    payload TEXT NOT NULL CHECK (json_valid(payload))
) STRICT;

PRAGMA user_version = 7;
