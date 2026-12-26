use rusqlite::Connection;
use std::path::Path;

// Старые примеры понижают версию нынешней базы перед проверкой переноса.
pub fn remove_delivery_tables(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE ai_jobs; DROP TABLE order_calls; DROP TABLE order_notices;
             DROP TABLE mailbox; DROP TABLE telegram; DROP TABLE skipped_files;
             DROP TABLE file_calls; DROP TABLE members; DROP TABLE dispatches;
             DROP TABLE notices; DROP TABLE demo_access;",
        )
        .unwrap();
}
