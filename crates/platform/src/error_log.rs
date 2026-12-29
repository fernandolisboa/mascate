//! The error log beside the database: what went wrong, with when, for the
//! owner to open. A release build on Windows has no console to print to.

use std::fmt::Display;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Local};

const FILE: &str = "erros.log";
/// The log before this one: together they hold at most twice the limit.
const PREVIOUS: &str = "erros.anterior.log";
const LIMIT: u64 = 1024 * 1024;

pub struct ErrorLog {
    path: PathBuf,
    limit: u64,
    /// One writer at a time, so a rotation loses no line.
    writing: Mutex<()>,
}

impl ErrorLog {
    pub fn new(folder: &Path) -> Self {
        Self {
            path: folder.join(FILE),
            limit: LIMIT,
            writing: Mutex::new(()),
        }
    }

    /// Rotates past `limit` bytes instead of the default.
    pub fn with_limit(mut self, limit: u64) -> Self {
        self.limit = limit;
        self
    }

    /// The log file, created empty when nothing went wrong yet, so it can
    /// always be opened.
    pub fn file(&self) -> io::Result<PathBuf> {
        let _writing = self.writing.lock().unwrap_or_else(|held| held.into_inner());
        self.append()?;
        Ok(self.path.clone())
    }

    /// Adds `message`, without the query strings of its addresses, where
    /// some Platforms carry tokens.
    pub fn record(&self, at: DateTime<Local>, message: &str) -> io::Result<()> {
        let _writing = self.writing.lock().unwrap_or_else(|held| held.into_inner());
        if fs::metadata(&self.path).is_ok_and(|log| log.len() >= self.limit) {
            // A log held open by an editor may refuse to move: the line still
            // goes in, and the next one tries again.
            let _ = fs::rename(&self.path, self.path.with_file_name(PREVIOUS));
        }
        let message = without_queries(message).replace('\n', "\n    ");
        writeln!(
            self.append()?,
            "{} {message}",
            at.format("%Y-%m-%d %H:%M:%S")
        )
    }

    fn append(&self) -> io::Result<File> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        File::options().create(true).append(true).open(&self.path)
    }
}

fn without_queries(message: &str) -> String {
    let mut kept = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(start) = rest.find("://") {
        let (before, address) = rest.split_at(start);
        let end = address
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>'))
            .unwrap_or(address.len());
        let (address, after) = address.split_at(end);
        kept.push_str(before);
        match address.split_once('?') {
            Some((path, _)) => {
                kept.push_str(path);
                kept.push_str("?…");
            }
            None => kept.push_str(address),
        }
        rest = after;
    }
    kept.push_str(rest);
    kept
}

static APP_LOG: OnceLock<ErrorLog> = OnceLock::new();

/// Sends this process's errors and panics to the log in `folder` from now
/// on. Only the first call counts.
pub fn start_error_log(folder: &Path) {
    if APP_LOG.set(ErrorLog::new(folder)).is_err() {
        return;
    }
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        write(format_args!("{panic}"));
        print(panic);
    }));
}

/// The app's log file, ready to open; `None` before `start_error_log`.
pub fn error_log_file() -> Option<io::Result<PathBuf>> {
    APP_LOG.get().map(ErrorLog::file)
}

/// Prints an error and keeps it in the log. Use through `log_error!`.
pub fn report_error(message: impl Display) {
    eprintln!("{message}");
    write(message);
}

fn write(message: impl Display) {
    if let Some(log) = APP_LOG.get()
        && let Err(error) = log.record(Local::now(), &message.to_string())
    {
        eprintln!("could not write the error log: {error}");
    }
}

/// `eprintln!` that also reaches the error log.
#[macro_export]
macro_rules! log_error {
    ($($argument:tt)*) => {
        $crate::report_error(format_args!($($argument)*))
    };
}
