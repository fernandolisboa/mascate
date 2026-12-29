//! A file of the app holds one screen or one part of it: past this many
//! lines, a part of the screen becomes a module of its own (#270).

use std::path::{Path, PathBuf};

const MOST_LINES: usize = 1_500;

fn rust_files(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder)
        .expect("the app's sources are here")
        .flatten()
        .map(|entry| entry.path())
        .flat_map(|path| {
            if path.is_dir() {
                rust_files(&path)
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                vec![path]
            } else {
                Vec::new()
            }
        })
        .collect()
}

#[test]
fn no_file_of_the_app_grows_past_the_limit() {
    let files = rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src"));
    assert!(!files.is_empty());

    let past: Vec<String> = files
        .iter()
        .map(|file| (file, std::fs::read_to_string(file).unwrap().lines().count()))
        .filter(|(_, lines)| *lines > MOST_LINES)
        .map(|(file, lines)| format!("{}: {lines} lines", file.display()))
        .collect();

    assert!(past.is_empty(), "{past:#?}");
}
