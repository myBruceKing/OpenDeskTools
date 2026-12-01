use rusqlite::{Connection, TransactionBehavior};

use super::{StorageError, StorageService};

// Versions are one-based. Append migrations so recorded versions keep their meaning.
const MIGRATIONS: &[&str] = &[
    "", // Version 1 created only the migration ledger.
    include_str!("migrations/002_application_settings.sql"),
    include_str!("migrations/003_clipboard_history.sql"),
    include_str!("migrations/004_clipboard_revision.sql"),
    include_str!("migrations/005_clipboard_files.sql"),
    include_str!("migrations/006_usage_statistics.sql"),
];

const CURRENT_VERSION_QUERY: &str = "SELECT COALESCE(MAX(version), 0) FROM schema_migrations";

pub(super) const LATEST_SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

impl StorageService {
    pub fn migration_version(&self) -> Result<u32, StorageError> {
        let version = self.query_i64(CURRENT_VERSION_QUERY, &[])?;
        u32::try_from(version).map_err(|_| StorageError::UnsupportedSchemaVersion {
            found: u32::MAX,
            supported: LATEST_SCHEMA_VERSION,
        })
    }
}

pub(super) fn initialize(connection: &mut Connection) -> Result<(), StorageError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL,
            applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );",
    )?;

    let current_version: u32 =
        transaction.query_row(CURRENT_VERSION_QUERY, [], |row| row.get(0))?;
    if current_version > LATEST_SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchemaVersion {
            found: current_version,
            supported: LATEST_SCHEMA_VERSION,
        });
    }

    for version in current_version + 1..=LATEST_SCHEMA_VERSION {
        transaction.execute_batch(MIGRATIONS[(version - 1) as usize])?;
        transaction.execute(
            "INSERT INTO schema_migrations (version) VALUES (?1)",
            [version],
        )?;
    }
    transaction.commit()?;

    // Some existing databases at the current version still lack this index.
    connection.execute_batch(
        "CREATE INDEX IF NOT EXISTS clipboard_history_file_path_idx
            ON clipboard_history (file_path);",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_migration_failure_rolls_back_all_pending_versions() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL);
                 INSERT INTO schema_migrations (version) VALUES (1);
                 CREATE TABLE usage_statistics_daily (legacy INTEGER);",
            )
            .unwrap();

        assert!(matches!(
            initialize(&mut connection),
            Err(StorageError::Sql(_))
        ));

        let version: u32 = connection
            .query_row(CURRENT_VERSION_QUERY, [], |row| row.get(0))
            .unwrap();
        let created_tables: u32 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('application_settings', 'clipboard_history')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((version, created_tables), (1, 0));
    }
}
