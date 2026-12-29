//! How the app's own sources are kept readable (#270): files of one subject,
//! and one piece for each thing that many screens show.

use std::path::{Path, PathBuf};

/// A file of the app holds one screen or one part of it: past this many
/// lines, a part of the screen becomes a module of its own.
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

/// Each source of the app: its path from the sources' folder, with "/", and
/// what it says.
fn sources() -> Vec<(String, String)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src");
    let files: Vec<_> = rust_files(&folder)
        .into_iter()
        .map(|file| {
            let name = file.strip_prefix(&folder).unwrap().components();
            let name: Vec<_> = name
                .map(|part| part.as_os_str().to_string_lossy())
                .collect();
            (name.join("/"), std::fs::read_to_string(&file).unwrap())
        })
        .collect();
    assert!(!files.is_empty());
    files
}

#[test]
fn no_file_of_the_app_grows_past_the_limit() {
    let past: Vec<String> = sources()
        .iter()
        .map(|(file, source)| (file, source.lines().count()))
        .filter(|(_, lines)| *lines > MOST_LINES)
        .map(|(file, lines)| format!("{file}: {lines} lines"))
        .collect();

    assert!(past.is_empty(), "{past:#?}");
}

/// Something only its shared piece spells out.
struct Shared {
    /// The code, without its spaces.
    spelled: &'static str,
    home: &'static str,
    instead: &'static str,
}

const SHARED: [Shared; 3] = [
    Shared {
        spelled: ".cursor_pointer()",
        home: "keyboard.rs",
        instead: "keyboard::stop, which Tab reaches too",
    },
    Shared {
        spelled: ".border_color(t.frame).bg(t.surface)",
        home: "kit.rs",
        instead: "kit::Framed",
    },
    Shared {
        spelled: "TabBar::new(",
        home: "kit.rs",
        instead: "kit::tab_bar",
    },
];

/// The controls `controls.rs` has scroll into sight, by gpui-kit's module.
const CONTROLS: [(&str, &[&str]); 4] = [
    ("gpui_kit::component::button::", &["Button"]),
    ("gpui_kit::component::checkbox::", &["Checkbox"]),
    (
        "gpui_kit::component::input::",
        &["Input", "NumberInput", "Textarea"],
    ),
    ("gpui_kit::component::select::", &["Select"]),
];

/// The window's own bar and menu, which never scroll, open menus from
/// gpui-kit's button.
const NEVER_SCROLL: [&str; 2] = ["title_bar.rs", "layout/studio.rs"];

/// The controls `source`, without its spaces, imports past `controls.rs`.
fn stock_controls(source: &str) -> Vec<&str> {
    CONTROLS
        .iter()
        .flat_map(|(module, controls)| {
            source
                .split(module)
                .skip(1)
                .flat_map(|rest| {
                    rest.split(';')
                        .next()
                        .unwrap_or_default()
                        .split(|letter: char| !letter.is_alphanumeric())
                })
                .filter(|name| controls.contains(name))
        })
        .collect()
}

#[test]
fn screens_use_the_shared_pieces() {
    let mut own = Vec::new();
    for (file, source) in sources() {
        let source: String = source.split_whitespace().collect();
        for shared in &SHARED {
            if file != shared.home && file != "controls.rs" && source.contains(shared.spelled) {
                own.push(format!(
                    "{file}: {} is for {}",
                    shared.spelled, shared.instead
                ));
            }
        }
        if file != "controls.rs" && !NEVER_SCROLL.contains(&file.as_str()) {
            own.extend(
                stock_controls(&source)
                    .into_iter()
                    .map(|control| format!("{file}: {control} comes from crate::controls")),
            );
        }
    }

    assert!(own.is_empty(), "{own:#?}");
}

#[test]
fn an_import_of_a_stock_control_is_told_whatever_comes_with_it() {
    let found = |source: &str| stock_controls(&source.split_whitespace().collect::<String>()).len();
    assert_eq!(found("use gpui_kit::component::button::Button;"), 1);
    assert_eq!(
        found("use gpui_kit::component::input::{\n    Input, InputState, Textarea,\n};"),
        2
    );
    assert_eq!(
        found("use gpui_kit::component::button::ButtonVariants as _;"),
        0
    );
}
