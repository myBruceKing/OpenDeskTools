use std::sync::Arc;

use rusqlite::params;
use thiserror::Error;

use super::storage::{StorageError, StorageService};

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageAction {
    ClipboardPanel,
    ClipboardQrConversion,
    ScreenshotCapture,
    PinImage,
    ToolMenu,
}

impl UsageAction {
    fn estimated_saved_seconds(self) -> i64 {
        match self {
            Self::ClipboardPanel => 5,
            Self::ClipboardQrConversion => 20,
            Self::ScreenshotCapture => 10,
            Self::PinImage => 5,
            Self::ToolMenu => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageStatisticsSnapshot {
    pub today_triggers: u64,
    pub week_triggers: u64,
    pub month_triggers: u64,
    pub saved_seconds_this_month: u64,
}

#[derive(Debug, Error)]
pub enum UsageStatisticsError {
    #[error("failed to access usage statistics storage: {0}")]
    Storage(#[from] StorageError),
    #[error("usage statistics contains an invalid {field} aggregate: {value}")]
    InvalidAggregate { field: &'static str, value: i64 },
}

#[derive(Debug)]
pub struct UsageStatisticsService {
    storage: Arc<StorageService>,
}

impl UsageStatisticsService {
    pub fn new(storage: Arc<StorageService>) -> Self {
        Self { storage }
    }

    pub fn record_success(&self, action: UsageAction) -> Result<(), UsageStatisticsError> {
        let saved_seconds = action.estimated_saved_seconds();
        self.storage.transaction(|transaction| {
            transaction.execute(
                "INSERT INTO usage_statistics_daily (day, trigger_count, saved_seconds)
                 VALUES (date('now', 'localtime'), 1, ?1)
                 ON CONFLICT(day) DO UPDATE SET
                    trigger_count = MIN(trigger_count + 1, ?2),
                    saved_seconds = MIN(saved_seconds + excluded.saved_seconds, ?2)",
                params![saved_seconds, MAX_SAFE_INTEGER],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    pub fn snapshot(&self) -> Result<UsageStatisticsSnapshot, UsageStatisticsError> {
        self.snapshot_for_day(None)
    }

    fn snapshot_for_day(
        &self,
        today: Option<&str>,
    ) -> Result<UsageStatisticsSnapshot, UsageStatisticsError> {
        let (today_triggers, week_triggers, month_triggers, saved_seconds_this_month) =
            self.storage.read(|connection| {
                Ok(connection.query_row(
                    "WITH local_day AS (
                        SELECT coalesce(?1, date('now', 'localtime')) AS today
                    ), bounds AS (
                        SELECT today,
                               date(today, '-6 days', 'weekday 1') AS week_start,
                               date(today, 'start of month') AS month_start
                        FROM local_day
                    )
                    SELECT coalesce(sum(trigger_count) FILTER (WHERE day = today), 0),
                           coalesce(sum(trigger_count) FILTER (WHERE day >= week_start), 0),
                           coalesce(sum(trigger_count) FILTER (WHERE day >= month_start), 0),
                           coalesce(sum(saved_seconds) FILTER (WHERE day >= month_start), 0)
                    FROM bounds CROSS JOIN usage_statistics_daily
                    WHERE day BETWEEN min(week_start, month_start) AND today",
                    [today],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                )?)
            })?;

        Ok(UsageStatisticsSnapshot {
            today_triggers: to_u64("today trigger", today_triggers)?,
            week_triggers: to_u64("week trigger", week_triggers)?,
            month_triggers: to_u64("month trigger", month_triggers)?,
            saved_seconds_this_month: to_u64("saved seconds this month", saved_seconds_this_month)?,
        })
    }
}

fn to_u64(field: &'static str, value: i64) -> Result<u64, UsageStatisticsError> {
    u64::try_from(value).map_err(|_| UsageStatisticsError::InvalidAggregate { field, value })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn service() -> (
        tempfile::TempDir,
        Arc<StorageService>,
        UsageStatisticsService,
    ) {
        let temp = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(temp.path().join("data")).unwrap());
        let service = UsageStatisticsService::new(Arc::clone(&storage));
        (temp, storage, service)
    }

    #[test]
    fn records_successful_actions_in_the_current_local_day() {
        let (_temp, _storage, service) = service();

        service.record_success(UsageAction::ClipboardPanel).unwrap();
        service.record_success(UsageAction::ToolMenu).unwrap();
        service
            .record_success(UsageAction::ClipboardQrConversion)
            .unwrap();

        let snapshot = service.snapshot().unwrap();
        assert_eq!(snapshot.today_triggers, 3);
        assert_eq!(snapshot.week_triggers, 3);
        assert_eq!(snapshot.month_triggers, 3);
        assert_eq!(snapshot.saved_seconds_this_month, 30);
    }

    #[test]
    fn snapshot_uses_monday_week_and_excludes_future_rows() {
        let (_temp, storage, service) = service();
        storage
            .transaction(|transaction| {
                for (day, triggers, seconds) in [
                    ("2026-07-19", 2, 20),
                    ("2026-07-20", 3, 30),
                    ("2026-07-22", 5, 50),
                    ("2026-07-23", 7, 70),
                    ("2026-07-24", 11, 110),
                    ("2026-06-30", 13, 130),
                ] {
                    transaction.execute(
                        "INSERT INTO usage_statistics_daily (
                            day, trigger_count, saved_seconds
                         ) VALUES (?1, ?2, ?3)",
                        params![day, triggers, seconds],
                    )?;
                }
                Ok(())
            })
            .unwrap();

        let snapshot = service.snapshot_for_day(Some("2026-07-23")).unwrap();
        assert_eq!(snapshot.today_triggers, 7);
        assert_eq!(snapshot.week_triggers, 15);
        assert_eq!(snapshot.month_triggers, 17);
        assert_eq!(snapshot.saved_seconds_this_month, 170);
    }

    #[test]
    fn monday_resets_the_week_even_when_the_previous_week_crossed_new_year() {
        let (_temp, storage, service) = service();
        let snapshot = |day| service.snapshot_for_day(Some(day)).unwrap();
        assert_eq!(snapshot("2026-01-01").today_triggers, 0);
        storage
            .transaction(|tx| {
                tx.execute_batch(
                    "INSERT INTO usage_statistics_daily VALUES
                 ('2025-12-28', 32, 320), ('2025-12-29', 16, 160),
                 ('2026-01-01', 8, 80), ('2026-01-04', 4, 40), ('2026-01-05', 2, 20);",
                )?;
                Ok(())
            })
            .unwrap();
        let sunday = snapshot("2026-01-04");
        assert_eq!(sunday.week_triggers, 28);
        assert_eq!(sunday.month_triggers, 12);
        assert_eq!(sunday.saved_seconds_this_month, 120);
        assert_eq!(snapshot("2026-01-05").week_triggers, 2);
    }
}
