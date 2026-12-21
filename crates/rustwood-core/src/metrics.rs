use chrono::{DateTime, Duration, Timelike, Utc};
use serde::Serialize;
use sqlx::{AnyPool, FromRow};

use crate::error::CoreError;

pub const INBOUND_MESSAGES: &str = "smtp_inbound_messages";
pub const INBOUND_BYTES: &str = "smtp_inbound_bytes";
pub const SUBMITTED_MESSAGES: &str = "smtp_submitted_messages";
pub const SUBMITTED_BYTES: &str = "smtp_submitted_bytes";
pub const DELIVERED_MESSAGES: &str = "delivery_delivered";
pub const FAILED_DELIVERIES: &str = "delivery_failed";
pub const DEFERRED_DELIVERIES: &str = "delivery_deferred";
pub const BOUNCES_ENQUEUED: &str = "bounces_enqueued";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TrafficTotals {
    pub inbound_messages: i64,
    pub inbound_bytes: i64,
    pub submitted_messages: i64,
    pub submitted_bytes: i64,
    pub delivered_messages: i64,
    pub failed_deliveries: i64,
    pub deferred_deliveries: i64,
    pub bounces_enqueued: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrafficHour {
    pub bucket: String,
    pub inbound_messages: i64,
    pub inbound_bytes: i64,
    pub submitted_messages: i64,
    pub submitted_bytes: i64,
    pub delivered_messages: i64,
    pub failed_deliveries: i64,
    pub deferred_deliveries: i64,
    pub bounces_enqueued: i64,
}

impl TrafficHour {
    fn new(bucket: String) -> Self {
        Self {
            bucket,
            inbound_messages: 0,
            inbound_bytes: 0,
            submitted_messages: 0,
            submitted_bytes: 0,
            delivered_messages: 0,
            failed_deliveries: 0,
            deferred_deliveries: 0,
            bounces_enqueued: 0,
        }
    }

    fn apply(&mut self, name: &str, value: i64) {
        match name {
            INBOUND_MESSAGES => self.inbound_messages = value,
            INBOUND_BYTES => self.inbound_bytes = value,
            SUBMITTED_MESSAGES => self.submitted_messages = value,
            SUBMITTED_BYTES => self.submitted_bytes = value,
            DELIVERED_MESSAGES => self.delivered_messages = value,
            FAILED_DELIVERIES => self.failed_deliveries = value,
            DEFERRED_DELIVERIES => self.deferred_deliveries = value,
            BOUNCES_ENQUEUED => self.bounces_enqueued = value,
            _ => {}
        }
    }
}

#[derive(FromRow)]
struct MetricRow {
    bucket: String,
    name: String,
    value: i64,
}

#[derive(FromRow)]
struct TotalRow {
    name: String,
    value: i64,
}

pub async fn record(pool: &AnyPool, name: &str, amount: i64) -> Result<(), CoreError> {
    record_many(pool, &[(name, amount)]).await
}

pub async fn record_many(pool: &AnyPool, entries: &[(&str, i64)]) -> Result<(), CoreError> {
    let entries = entries
        .iter()
        .copied()
        .filter(|(_, amount)| *amount > 0)
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return Ok(());
    }

    let bucket = hour_bucket(Utc::now());
    let mut transaction = pool.begin().await?;
    for (name, amount) in entries {
        sqlx::query(
            "INSERT INTO metrics_hourly (bucket, name, value)
             VALUES ($1, $2, $3)
             ON CONFLICT (bucket, name)
             DO UPDATE SET value = metrics_hourly.value + excluded.value",
        )
        .bind(&bucket)
        .bind(name)
        .bind(amount)
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(())
}

pub async fn totals(pool: &AnyPool, hours: u32) -> Result<TrafficTotals, CoreError> {
    let (start, _) = window(hours);
    let rows = sqlx::query_as::<_, TotalRow>(
        "SELECT name, CAST(SUM(value) AS BIGINT) AS value
         FROM metrics_hourly
         WHERE bucket >= $1
         GROUP BY name",
    )
    .bind(start)
    .fetch_all(pool)
    .await?;

    let mut totals = TrafficTotals::default();
    for row in rows {
        match row.name.as_str() {
            INBOUND_MESSAGES => totals.inbound_messages = row.value,
            INBOUND_BYTES => totals.inbound_bytes = row.value,
            SUBMITTED_MESSAGES => totals.submitted_messages = row.value,
            SUBMITTED_BYTES => totals.submitted_bytes = row.value,
            DELIVERED_MESSAGES => totals.delivered_messages = row.value,
            FAILED_DELIVERIES => totals.failed_deliveries = row.value,
            DEFERRED_DELIVERIES => totals.deferred_deliveries = row.value,
            BOUNCES_ENQUEUED => totals.bounces_enqueued = row.value,
            _ => {}
        }
    }
    Ok(totals)
}

pub async fn hourly(pool: &AnyPool, hours: u32) -> Result<Vec<TrafficHour>, CoreError> {
    let hours = hours.clamp(1, 168);
    let (start, buckets) = window(hours);
    let rows = sqlx::query_as::<_, MetricRow>(
        "SELECT bucket, name, value
         FROM metrics_hourly
         WHERE bucket >= $1
         ORDER BY bucket",
    )
    .bind(&start)
    .fetch_all(pool)
    .await?;

    let mut series = buckets
        .iter()
        .cloned()
        .map(TrafficHour::new)
        .collect::<Vec<_>>();
    for row in rows {
        let Some(index) = buckets.iter().position(|bucket| bucket == &row.bucket) else {
            continue;
        };
        if let Some(point) = series.get_mut(index) {
            point.apply(&row.name, row.value);
        }
    }
    Ok(series)
}

fn window(hours: u32) -> (String, Vec<String>) {
    let hours = hours.clamp(1, 168);
    let now = Utc::now();
    let current = hour_start(now);
    let start_time = current - Duration::hours(hours as i64 - 1);
    let mut buckets = Vec::with_capacity(hours as usize);
    for offset in 0..hours {
        buckets.push(hour_bucket(current - Duration::hours(offset as i64)));
    }
    buckets.reverse();
    (hour_bucket(start_time), buckets)
}

fn hour_start(time: DateTime<Utc>) -> DateTime<Utc> {
    time - Duration::minutes(time.minute() as i64)
        - Duration::seconds(time.second() as i64)
        - Duration::nanoseconds(time.nanosecond() as i64)
}

fn hour_bucket(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%dT%H:00:00Z").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[tokio::test]
    async fn traffic_counters_are_aggregated_and_windowed() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().to_path_buf(),
            ..Default::default()
        };
        let pool = crate::db::connect(&config).await.unwrap();

        record_many(
            &pool,
            &[
                (INBOUND_MESSAGES, 1),
                (INBOUND_BYTES, 100),
                (SUBMITTED_MESSAGES, 1),
                (SUBMITTED_BYTES, 50),
                (DELIVERED_MESSAGES, 1),
            ],
        )
        .await
        .unwrap();
        record(&pool, INBOUND_MESSAGES, 1).await.unwrap();
        record(&pool, FAILED_DELIVERIES, 1).await.unwrap();

        let totals = totals(&pool, 1).await.unwrap();
        assert_eq!(totals.inbound_messages, 2);
        assert_eq!(totals.inbound_bytes, 100);
        assert_eq!(totals.submitted_messages, 1);
        assert_eq!(totals.submitted_bytes, 50);
        assert_eq!(totals.delivered_messages, 1);
        assert_eq!(totals.failed_deliveries, 1);

        let series = hourly(&pool, 1).await.unwrap();
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].inbound_messages, 2);
        assert_eq!(series[0].failed_deliveries, 1);

        pool.close().await;
    }
}
