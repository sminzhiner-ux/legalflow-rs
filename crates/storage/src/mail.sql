CREATE TABLE mail_receipts (
    uid INTEGER PRIMARY KEY,
    review TEXT CHECK (review IS NULL OR json_valid(review))
) STRICT;

PRAGMA user_version = 10;
