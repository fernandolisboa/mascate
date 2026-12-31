//! Erasing data past its time inside the copies of the database (ADR 0043):
//! every Backup already written and the database a restore replaced. A copy
//! is never edited where it is: a clean one is written beside it, checked,
//! and takes its place whole.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};

use chrono::{Days, NaiveTime, TimeDelta};
use libsql::{OpenFlags, params};
use mascate_kernel::{Record, Timestamp};

use super::{
    BackupError, Backups, RestoreError, SIDECARS, check_integrity, list_folder, open_file,
    open_read_only, replaced_path, text, with_suffix,
};
use crate::migrations::has_table;
use crate::{Connection, Migration, stored};

/// A leftover of a copy cut short is this old before it goes, so none still
/// being written is touched.
const LEFTOVER_AGE: Duration = Duration::from_secs(24 * 60 * 60);

const PAST_FOLDERS: &str = "platform_past_backup_folders";

pub(crate) const CREATE_PAST_BACKUP_FOLDERS: Migration = Migration {
    version: 10,
    name: "create past backup folders",
    risky: false,
    sql: "CREATE TABLE platform_past_backup_folders (
        id         TEXT PRIMARY KEY,
        folder     TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        deleted_at TEXT
    );",
};

/// Data a module keeps for a limited time only. It names nothing a later
/// migration renamed, since a copy stays at the version that wrote it.
#[derive(Debug, Clone, Copy)]
pub struct Erasure {
    pub table: &'static str,
    /// The condition on the rows to erase, `?1` being the time their data
    /// has to be older than.
    pub expired: &'static str,
    /// What the erasing sets on them, `?2` being now. In a copy it leaves
    /// `updated_at` alone: a Merge Import would take the row for the newer.
    pub erase: &'static str,
}

/// A copy whose expired data could not be erased. The copy is as it was.
#[derive(Debug, thiserror::Error)]
#[error("could not erase expired data from {}: {cause}", path.display())]
pub struct ErasureError {
    pub path: PathBuf,
    #[source]
    pub cause: RestoreError,
}

/// The copies found clean of data older than `before`.
#[derive(Default)]
pub(super) struct Cleaned {
    before: Option<Timestamp>,
    copies: HashSet<PathBuf>,
}

impl Backups {
    /// Erases what `erasure` keeps for `keep_for` and is past it from every
    /// Backup, in the folders used before too, and from the database a
    /// restore replaced. Returns how many copies changed. A copy that fails
    /// stops no other and is tried again on the next call.
    ///
    /// What expires later today goes now, so a day rewrites a copy once and
    /// not at every call.
    pub async fn erase_expired(
        &self,
        erasure: &Erasure,
        keep_for: TimeDelta,
    ) -> Result<usize, ErasureError> {
        let tomorrow = (self.clock.now().date_naive() + Days::new(1)).and_time(NaiveTime::MIN);
        let before = tomorrow.and_utc() - keep_for;
        let mut failed = None;
        let mut changed = 0;
        for copy in self.copies(&mut failed).await? {
            if self.is_clean(&copy, before) {
                continue;
            }
            match self.erase_in(&copy, erasure, before).await {
                Ok(erased) => {
                    changed += usize::from(erased);
                    self.keep_clean(copy, before);
                }
                // Pruned since it was listed.
                Err(_) if !copy.exists() => {}
                Err(cause) => {
                    failed.get_or_insert(ErasureError { path: copy, cause });
                }
            }
        }
        failed.map_or(Ok(changed), Err)
    }

    /// Every copy of the database the app keeps, with what an interrupted
    /// one left beside them removed.
    async fn copies(
        &self,
        failed: &mut Option<ErasureError>,
    ) -> Result<Vec<PathBuf>, ErasureError> {
        let database = self.database.path();
        let unreadable = |error: BackupError| ErasureError {
            path: database.to_path_buf(),
            cause: error.into(),
        };
        let folder = self.settings().await.map_err(unreadable)?.folder;
        let past = self
            .past_folders()
            .await
            .map_err(|error| unreadable(error.into()))?;

        let mut copies = Vec::new();
        remove_leftovers(&folder);
        match list_folder(&folder) {
            Ok(backups) => copies.extend(backups.into_iter().map(|backup| backup.path)),
            Err(error) => {
                *failed = Some(ErasureError {
                    path: folder.clone(),
                    cause: error.into(),
                });
            }
        }
        for past in past.into_iter().filter(|past| *past != folder) {
            remove_leftovers(&past);
            // A disk no longer plugged in is no failure: its Backups are
            // cleaned when it comes back.
            let backups = list_folder(&past).unwrap_or_default();
            copies.extend(backups.into_iter().map(|backup| backup.path));
        }
        if let Some(data) = database.parent() {
            remove_leftovers(data);
        }
        let replaced = replaced_path(database);
        if replaced.is_file() {
            copies.push(replaced);
        }
        Ok(copies)
    }

    /// The folders Backups went to before the current one, the default
    /// among them.
    async fn past_folders(&self) -> Result<BTreeSet<PathBuf>, libsql::Error> {
        let mut folders = BTreeSet::from([self.default_folder.clone()]);
        let mut rows = self
            .database
            .connection()
            .query(
                "SELECT folder FROM platform_past_backup_folders WHERE deleted_at IS NULL",
                (),
            )
            .await?;
        while let Some(row) = rows.next().await? {
            folders.insert(PathBuf::from(row.get::<String>(0)?));
        }
        Ok(folders)
    }

    /// Remembers `folder`, about to give way to another: its Backups stay
    /// there and still have data to lose.
    pub(super) async fn remember_folder(&self, folder: &Path) -> Result<(), BackupError> {
        // Saved before the migrations ran.
        if !has_table(self.database.connection(), PAST_FOLDERS).await? {
            return Ok(());
        }
        let record = Record::new(self.ids.as_ref(), self.clock.as_ref());
        self.database
            .connection()
            .execute(
                "INSERT INTO platform_past_backup_folders (id, folder, created_at, updated_at)
                 SELECT ?1, ?2, ?3, ?4
                 WHERE NOT EXISTS (SELECT 1 FROM platform_past_backup_folders
                                   WHERE folder = ?2 AND deleted_at IS NULL)",
                params![
                    record.id.to_string(),
                    text(folder)?,
                    stored(record.created_at),
                    stored(record.updated_at)
                ],
            )
            .await?;
        Ok(())
    }

    fn is_clean(&self, copy: &Path, before: Timestamp) -> bool {
        let cleaned = self.cleaned.lock().unwrap_or_else(PoisonError::into_inner);
        cleaned.before == Some(before) && cleaned.copies.contains(copy)
    }

    fn keep_clean(&self, copy: PathBuf, before: Timestamp) {
        let mut cleaned = self.cleaned.lock().unwrap_or_else(PoisonError::into_inner);
        if cleaned.before != Some(before) {
            *cleaned = Cleaned {
                before: Some(before),
                copies: HashSet::new(),
            };
        }
        cleaned.copies.insert(copy);
    }

    /// Whether `copy` held expired data, now gone from it.
    async fn erase_in(
        &self,
        copy: &Path,
        erasure: &Erasure,
        before: Timestamp,
    ) -> Result<bool, RestoreError> {
        let replaced = copy == replaced_path(self.database.path());
        if replaced || SIDECARS.iter().any(|end| with_suffix(copy, end).exists()) {
            settle_journal(copy).await?;
        }
        let source = open_read_only(copy).await?;
        if !holds_expired(&source.connection, erasure, before)
            .await
            .map_err(BackupError::from)?
        {
            return Ok(false);
        }
        // Copying a damaged file could drop what is still readable in it.
        check_integrity(&source.connection, copy).await?;
        let clean = self.temporary_beside(copy);
        let written = async {
            source
                .connection
                .execute("VACUUM INTO ?1", [text(&clean)?])
                .await
                .map_err(BackupError::from)?;
            // Closed first: Windows does not replace a file that is open.
            drop(source);
            self.erase_all(&clean, erasure, before).await?;
            super::rename(&clean, copy)?;
            Ok(true)
        }
        .await;
        if written.is_err() {
            let _ = std::fs::remove_file(&clean);
        }
        written
    }

    /// Erases the expired data in `file`, a copy nothing else has open, and
    /// checks what came of it.
    async fn erase_all(
        &self,
        file: &Path,
        erasure: &Erasure,
        before: Timestamp,
    ) -> Result<(), RestoreError> {
        let opened = open_file(file, OpenFlags::SQLITE_OPEN_READ_WRITE).await?;
        let on = &opened.connection;
        let erase = async {
            // On disk, the journal would keep the erased data when cut short.
            on.query("PRAGMA journal_mode = MEMORY", ()).await?;
            on.execute(
                &format!(
                    "UPDATE {} SET {} WHERE {}",
                    erasure.table, erasure.erase, erasure.expired
                ),
                [stored(before), stored(self.clock.now())],
            )
            .await?;
            // The free space an update leaves still holds the old values.
            on.execute("VACUUM", ()).await
        };
        erase.await.map_err(BackupError::from)?;
        check_integrity(on, file).await
    }
}

/// Whether `on`, at whatever version, has rows `erasure` is due on.
async fn holds_expired(
    on: &Connection,
    erasure: &Erasure,
    before: Timestamp,
) -> Result<bool, libsql::Error> {
    if !has_table(on, erasure.table).await? {
        return Ok(false);
    }
    let mut rows = on
        .query(
            &format!(
                "SELECT 1 FROM {} WHERE {} LIMIT 1",
                erasure.table, erasure.expired
            ),
            [stored(before)],
        )
        .await?;
    Ok(rows.next().await?.is_some())
}

/// Brings what the journals beside `file` hold into it and removes them:
/// left there, they would be read into the clean copy that replaces it.
async fn settle_journal(file: &Path) -> Result<(), RestoreError> {
    let opened = open_file(file, OpenFlags::SQLITE_OPEN_READ_WRITE).await?;
    opened
        .connection
        .query("PRAGMA journal_mode = DELETE", ())
        .await
        .map_err(BackupError::from)?
        .next()
        .await
        .map_err(BackupError::from)?;
    Ok(())
}

/// Removes the unfinished copies an app that was cut short left in
/// `folder`. One that will not go now goes on a later call.
fn remove_leftovers(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_str().is_some_and(super::is_temporary);
        let old = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|file| file.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > LEFTOVER_AGE);
        if ours && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
