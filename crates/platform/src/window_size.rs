//! The window as the owner left it, kept between runs. The interface owns
//! what sizes are fine; this module keeps the last one, as it keeps the
//! appearance.

use libsql::Value;
use mascate_kernel::{Clock, IdGenerator};

use crate::{Database, Migration, single_row};

/// The window's size in logical pixels while not maximized, and whether it
/// was maximized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

const TABLE: &str = "platform_window_size";
const COLUMNS: &[&str] = &["width", "height", "maximized"];

pub(crate) const CREATE_WINDOW_SIZE: Migration = Migration {
    version: 8,
    name: "create window size",
    risky: false,
    sql: "CREATE TABLE platform_window_size (
        id         TEXT PRIMARY KEY,
        width      INTEGER NOT NULL,
        height     INTEGER NOT NULL,
        maximized  INTEGER NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        deleted_at TEXT
    );",
};

/// The saved window size, or `None` before one was saved.
pub async fn load_window_size(database: &Database) -> Result<Option<WindowSize>, libsql::Error> {
    let Some(row) = single_row::load(database.connection(), TABLE, COLUMNS).await? else {
        return Ok(None);
    };
    Ok(Some(WindowSize {
        width: row.get(0)?,
        height: row.get(1)?,
        maximized: row.get(2)?,
    }))
}

/// Saves `size` over the one already saved, if any.
pub async fn save_window_size(
    database: &Database,
    clock: &dyn Clock,
    ids: &dyn IdGenerator,
    size: WindowSize,
) -> Result<(), libsql::Error> {
    single_row::save(
        database.connection(),
        clock,
        ids,
        TABLE,
        COLUMNS,
        vec![
            Value::Integer(size.width.into()),
            Value::Integer(size.height.into()),
            Value::Integer(size.maximized.into()),
        ],
    )
    .await
}
