use rusqlite::Connection;
use std::path::Path;

// Старые примеры понижают версию нынешней базы перед проверкой переноса.
pub fn remove_delivery_tables(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE IF EXISTS file_calls; DROP TABLE IF EXISTS members; DROP TABLE IF EXISTS dispatches;
             DROP TABLE IF EXISTS notices; DROP TABLE IF EXISTS demo_access;
             DROP TABLE IF EXISTS telegram_actions; DROP TABLE IF EXISTS telegram_updates; DROP TABLE IF EXISTS telegram_bindings;",
        )
        .unwrap();
}
