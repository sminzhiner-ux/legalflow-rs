use rusqlite::Connection;
use std::path::Path;

// Старые примеры понижают версию нынешней базы перед проверкой переноса.
pub fn remove_delivery_tables(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE telegram_updates; DROP TABLE telegram_offset; DROP TABLE telegram_buttons;
             DROP TABLE telegram_dispatch_authorization;
             DROP TABLE telegram_case_access; DROP TABLE telegram_binding;
             DROP TABLE file_calls; DROP TABLE members; DROP TABLE dispatches;
             DROP TABLE notices; DROP TABLE demo_access;",
        )
        .unwrap();
}
