use std::{path::Path, sync::Once, time::Duration};

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use sqlx::{
    AnyPool,
    any::{AnyPoolOptions, install_default_drivers},
};

use crate::{
    config::{Config, DatabaseDriver},
    error::CoreError,
};

static SQLITE_PATH_ENCODE_SET: AsciiSet = CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

fn install_drivers() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(install_default_drivers);
}

fn sqlite_connection_url(database_path: &Path) -> String {
    let path = database_path.to_string_lossy().replace('\\', "/");
    let encoded = utf8_percent_encode(&path, &SQLITE_PATH_ENCODE_SET);
    format!("sqlite:{encoded}?mode=rwc")
}

fn pool_options(is_sqlite: bool) -> AnyPoolOptions {
    AnyPoolOptions::new()
        .max_connections(if is_sqlite { 8 } else { 10 })
        .acquire_timeout(Duration::from_secs(10))
        .after_connect(move |connection, _metadata| {
            Box::pin(async move {
                if is_sqlite {
                    for statement in [
                        "PRAGMA foreign_keys = ON",
                        "PRAGMA busy_timeout = 5000",
                        "PRAGMA synchronous = FULL",
                    ] {
                        sqlx::query(statement).execute(&mut *connection).await?;
                    }
                }

                Ok(())
            })
        })
}

pub fn map_unique_violation(error: sqlx::Error, message: &str) -> CoreError {
    if let sqlx::Error::Database(database_error) = &error
        && database_error.is_unique_violation()
    {
        return CoreError::Conflict(message.to_string());
    }

    CoreError::Database(error)
}

fn migrate_legacy_database_path(database_path: &Path) {
    if database_path.file_name().and_then(|name| name.to_str()) != Some("rustwood.db")
        || database_path.exists()
    {
        return;
    }
    let Some(parent) = database_path.parent() else {
        return;
    };
    if !parent.join("mailcore.db").exists() {
        return;
    }

    for suffix in ["", "-wal", "-shm"] {
        let legacy = parent.join(format!("mailcore.db{suffix}"));
        let destination = parent.join(format!("rustwood.db{suffix}"));
        if legacy.exists()
            && !destination.exists()
            && let Err(error) = std::fs::rename(&legacy, &destination)
        {
            tracing::warn!(
                from = %legacy.display(),
                to = %destination.display(),
                error = %error,
                "failed to migrate legacy SQLite filename"
            );
        }
    }
}

pub async fn connect(config: &Config) -> Result<AnyPool, CoreError> {
    install_drivers();

    match config.database.driver {
        DatabaseDriver::Sqlite => {
            let database_path = config
                .sqlite_path()
                .expect("SQLite driver always resolves a database path");

            if let Some(parent) = database_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            migrate_legacy_database_path(&database_path);

            let url = sqlite_connection_url(&database_path);
            let pool = pool_options(true).connect(&url).await?;

            sqlx::query("PRAGMA journal_mode = WAL")
                .execute(&pool)
                .await?;

            sqlx::migrate!("./migrations/sqlite")
                .run(&pool)
                .await
                .map_err(|error| CoreError::Migration(error.to_string()))?;

            Ok(pool)
        }
        DatabaseDriver::Postgres => {
            let url = config
                .database
                .url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| {
                    CoreError::Config(
                        "database.url is required when driver = \"postgres\"".to_string(),
                    )
                })?;

            let pool = pool_options(false).connect(url).await?;

            sqlx::migrate!("./migrations/postgres")
                .run(&pool)
                .await
                .map_err(|error| CoreError::Migration(error.to_string()))?;

            Ok(pool)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn creates_schema_and_enables_sqlite_pragmas() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().join("mail core"),
            ..Config::default()
        };
        let pool = connect(&config).await.unwrap();

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(foreign_keys, 1);

        let table_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('admins', 'domains', 'mailboxes')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(table_count, 3);

        pool.close().await;
    }

    #[test]
    fn sqlite_url_encodes_special_path_characters() {
        let url = sqlite_connection_url(Path::new("C:\\Rustwood\\data#1\\rustwood.db"));
        assert_eq!(url, "sqlite:C:/Rustwood/data%231/rustwood.db?mode=rwc");
    }
}
