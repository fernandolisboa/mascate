//! The label PDFs the app saves for the owner to print. Each one carries the
//! buyer's name and address, so it goes when the Order's buyer data does
//! (ADR 0018, ADR 0019).

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use crate::{OrderError, Orders};

/// The name the label of the Order `order` (the channel's id) is saved under.
pub(crate) fn file_name(order: &str) -> String {
    let order: String = order.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("etiqueta-{order}.pdf")
}

impl Orders {
    /// Deletes from `folder` the label of every Order whose buyer data is
    /// erased, and returns how many files went. Only a file under the exact
    /// name the app saves such a label as is touched. One that cannot be
    /// deleted, as while a viewer holds it open, stops no other and stays
    /// for the next call.
    pub async fn remove_expired_labels(&self, folder: &Path) -> Result<usize, OrderError> {
        let expired = self.expired_label_names().await?;
        let unreadable = |source| OrderError::LabelFile {
            path: folder.to_owned(),
            source,
        };
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(unreadable(error)),
        };
        let mut removed = 0;
        let mut failed = None;
        for entry in entries {
            let entry = entry.map_err(unreadable)?;
            let ours = entry
                .file_name()
                .to_str()
                .is_some_and(|name| expired.contains(name));
            if !ours || !entry.file_type().map_err(unreadable)?.is_file() {
                continue;
            }
            match std::fs::remove_file(entry.path()) {
                Ok(()) => removed += 1,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    failed.get_or_insert(OrderError::LabelFile {
                        path: entry.path(),
                        source,
                    });
                }
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(removed),
        }
    }

    /// The names of the labels due to go. A name an Order with its data
    /// still kept shares, as ids alike on two channels, stays.
    async fn expired_label_names(&self) -> Result<BTreeSet<String>, OrderError> {
        let mut rows = self
            .database
            .connection()
            .query(
                "SELECT channel_order_id, buyer_data_erased_at IS NOT NULL
                 FROM commerce_orders WHERE deleted_at IS NULL",
                (),
            )
            .await?;
        let mut expired = BTreeSet::new();
        let mut kept = BTreeSet::new();
        while let Some(row) = rows.next().await? {
            let name = file_name(&row.get::<String>(0)?);
            if row.get::<i64>(1)? != 0 {
                expired.insert(name);
            } else {
                kept.insert(name);
            }
        }
        Ok(&expired - &kept)
    }
}
