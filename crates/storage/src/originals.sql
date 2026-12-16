ALTER TABLE kad_pauses ADD COLUMN pending INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0,1));
PRAGMA user_version = 9;
