use std::{
    fs::{self, File},
    io::BufReader,
    path::Path,
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use tar::{Archive, Builder};

pub fn create_backup(data_dir: &Path, output: &Path) -> Result<()> {
    if !data_dir.is_dir() {
        bail!("data directory {} does not exist", data_dir.display());
    }

    if let Some(parent) = output.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create backup directory {}", parent.display()))?;
    }

    let file = File::create(output)
        .with_context(|| format!("failed to create backup {}", output.display()))?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = Builder::new(encoder);
    builder
        .append_dir_all(".", data_dir)
        .with_context(|| format!("failed to archive {}", data_dir.display()))?;
    let encoder = builder
        .into_inner()
        .context("failed to finish the backup archive")?;
    encoder
        .finish()
        .context("failed to finish the compressed backup")?;
    Ok(())
}

pub fn restore_backup(data_dir: &Path, input: &Path, force: bool) -> Result<()> {
    if data_dir.exists()
        && !force
        && fs::read_dir(data_dir)
            .with_context(|| format!("failed to read {}", data_dir.display()))?
            .next()
            .is_some()
    {
        bail!(
            "data directory {} is not empty; pass --force to replace it",
            data_dir.display()
        );
    }

    fs::create_dir_all(data_dir)
        .with_context(|| format!("failed to create {}", data_dir.display()))?;

    let stamp = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before the Unix epoch")?
        .as_nanos();
    let temporary = data_dir.join(format!(".rustwood-restore-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&temporary)
        .with_context(|| format!("failed to create {}", temporary.display()))?;

    let extracted = (|| -> Result<()> {
        let file = File::open(input)
            .with_context(|| format!("failed to open backup {}", input.display()))?;
        let decoder = GzDecoder::new(BufReader::new(file));
        let mut archive = Archive::new(decoder);
        archive
            .unpack(&temporary)
            .with_context(|| format!("failed to extract backup {}", input.display()))?;

        let looks_like_data = temporary.join("rustwood.db").exists()
            || temporary.join("rustwood.db-wal").exists()
            || temporary.join("messages").exists()
            || temporary.join("queue").exists();
        if !looks_like_data {
            bail!("archive does not look like a Rustwood data directory");
        }
        Ok(())
    })();

    if let Err(error) = extracted {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }

    for entry in
        fs::read_dir(data_dir).with_context(|| format!("failed to read {}", data_dir.display()))?
    {
        let entry = entry?;
        if entry.path() == temporary {
            continue;
        }
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())
                .with_context(|| format!("failed to remove {}", entry.path().display()))?;
        } else {
            fs::remove_file(entry.path())
                .with_context(|| format!("failed to remove {}", entry.path().display()))?;
        }
    }

    for entry in fs::read_dir(&temporary)
        .with_context(|| format!("failed to read {}", temporary.display()))?
    {
        let entry = entry?;
        let destination = data_dir.join(entry.file_name());
        fs::rename(entry.path(), &destination)
            .with_context(|| format!("failed to restore {}", destination.display()))?;
    }
    let _ = fs::remove_dir_all(&temporary);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_and_restore_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("data");
        fs::create_dir_all(data.join("messages")).unwrap();
        fs::write(data.join("rustwood.db"), b"database").unwrap();
        fs::write(
            data.join("messages").join("one.eml"),
            b"Subject: test\r\n\r\nbody",
        )
        .unwrap();
        let archive = directory.path().join("backup.tar.gz");

        create_backup(&data, &archive).unwrap();

        let restored = directory.path().join("restored");
        restore_backup(&restored, &archive, false).unwrap();
        assert_eq!(fs::read(restored.join("rustwood.db")).unwrap(), b"database");
        assert_eq!(
            fs::read(restored.join("messages").join("one.eml")).unwrap(),
            b"Subject: test\r\n\r\nbody"
        );
    }

    #[test]
    fn restore_into_an_empty_existing_directory_works_without_force() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("rustwood.db"), b"database").unwrap();
        let archive = directory.path().join("backup.tar.gz");
        create_backup(&data, &archive).unwrap();

        let restored = directory.path().join("restored");
        fs::create_dir_all(&restored).unwrap();
        restore_backup(&restored, &archive, false).unwrap();
        assert_eq!(fs::read(restored.join("rustwood.db")).unwrap(), b"database");
    }

    #[test]
    fn restore_refuses_to_replace_an_existing_data_directory_without_force() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("rustwood.db"), b"database").unwrap();
        let archive = directory.path().join("backup.tar.gz");
        create_backup(&data, &archive).unwrap();

        let error = restore_backup(&data, &archive, false).unwrap_err();
        assert!(error.to_string().contains("--force"));
    }
}
