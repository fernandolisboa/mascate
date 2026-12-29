//! The keys for what the owner does every day (#266). [`SHORTCUTS`] is the
//! one list of them: the shell answers to it and Settings shows it.

use gpui_kit::Keystroke;

use crate::parts::Place;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open(Place),
    /// To the search field of the list on screen.
    Search,
    NextTab,
    PreviousTab,
    LargerText,
    SmallerText,
    StandardText,
    /// To the list of shortcuts.
    Shortcuts,
}

impl Command {
    /// What it does, as Settings lists it.
    pub fn name(self) -> String {
        match self {
            Command::Open(place) => format!("Abrir {}", place.name()),
            Command::Search => "Buscar na lista da tela".into(),
            Command::NextTab => "Próxima aba".into(),
            Command::PreviousTab => "Aba anterior".into(),
            Command::LargerText => "Aumentar o texto".into(),
            Command::SmallerText => "Diminuir o texto".into(),
            Command::StandardText => "Texto no tamanho padrão".into(),
            Command::Shortcuts => "Ver os atalhos".into(),
        }
    }
}

/// Every shortcut, in the order Settings lists them. `secondary` is Ctrl, or
/// Command on macOS.
pub const SHORTCUTS: [(&str, Command); 16] = [
    ("secondary-1", Command::Open(Place::Today)),
    ("secondary-2", Command::Open(Place::Orders)),
    ("secondary-3", Command::Open(Place::Questions)),
    ("secondary-4", Command::Open(Place::Listings)),
    ("secondary-5", Command::Open(Place::Stock)),
    ("secondary-6", Command::Open(Place::Purchases)),
    ("secondary-7", Command::Open(Place::Sales)),
    ("secondary-8", Command::Open(Place::Dashboard)),
    ("secondary-,", Command::Open(Place::Settings)),
    ("secondary-f", Command::Search),
    ("ctrl-tab", Command::NextTab),
    ("ctrl-shift-tab", Command::PreviousTab),
    ("secondary-=", Command::LargerText),
    ("secondary--", Command::SmallerText),
    ("secondary-0", Command::StandardText),
    ("f1", Command::Shortcuts),
];

/// Other keys that ask for larger text: where "+" is its own key, or the
/// one over "=".
const ALSO_LARGER: [&str; 3] = ["secondary-+", "secondary-shift-=", "secondary-shift-+"];

/// What `pressed` asks for, if anything.
pub fn command(pressed: &Keystroke) -> Option<Command> {
    SHORTCUTS
        .into_iter()
        .chain(ALSO_LARGER.map(|keys| (keys, Command::LargerText)))
        .find(|(keys, _)| is(pressed, keys))
        .map(|(_, command)| command)
}

fn is(pressed: &Keystroke, keys: &str) -> bool {
    Keystroke::parse(keys)
        .is_ok_and(|wanted| wanted.key == pressed.key && wanted.modifiers == pressed.modifiers)
}

/// `keys` as the keyboard labels them: "Ctrl+Shift+Tab".
pub fn label(keys: &str) -> String {
    let secondary = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    // The key itself may be "-", which also separates.
    let (modifiers, key) = match keys.strip_suffix("--") {
        Some(modifiers) => (modifiers, "-"),
        None => keys.rsplit_once('-').unwrap_or(("", keys)),
    };
    let key = match key {
        "tab" => "Tab".to_owned(),
        "=" => "+".to_owned(),
        key => key.to_uppercase(),
    };
    modifiers
        .split('-')
        .filter(|modifier| !modifier.is_empty())
        .map(|modifier| match modifier {
            "secondary" => secondary,
            "ctrl" => "Ctrl",
            "shift" => "Shift",
            other => other,
        })
        .map(str::to_owned)
        .chain([key])
        .collect::<Vec<_>>()
        .join("+")
}

/// The tab `by` places after `current` among `all`, going around.
pub fn stepped<T: Copy + PartialEq>(all: &[T], current: T, by: isize) -> T {
    let at = all.iter().position(|tab| *tab == current).unwrap_or(0);
    let next = (at as isize + by).rem_euclid(all.len() as isize);
    all[next as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(keys: &str) -> Option<Command> {
        command(&Keystroke::parse(keys).unwrap())
    }

    #[test]
    fn every_shortcut_answers_to_its_keys_and_to_no_other_s() {
        for (keys, expected) in SHORTCUTS {
            assert_eq!(pressed(keys), Some(expected), "{keys}");
        }
    }

    #[test]
    fn typing_is_not_a_shortcut() {
        for keys in ["1", "f", "=", "tab", "shift-tab", "secondary-c", "alt-1"] {
            assert_eq!(pressed(keys), None, "{keys}");
        }
    }

    #[test]
    fn plus_makes_the_text_larger_wherever_the_key_is() {
        assert_eq!(pressed("secondary-+"), Some(Command::LargerText));
        assert_eq!(pressed("secondary-shift-="), Some(Command::LargerText));
    }

    #[test]
    fn keys_read_as_the_keyboard_labels_them() {
        assert_eq!(label("ctrl-shift-tab"), "Ctrl+Shift+Tab");
        assert_eq!(label("f1"), "F1");
        if !cfg!(target_os = "macos") {
            assert_eq!(label("secondary--"), "Ctrl+-");
            assert_eq!(label("secondary-="), "Ctrl++");
            assert_eq!(label("secondary-,"), "Ctrl+,");
            assert_eq!(label("secondary-f"), "Ctrl+F");
        }
    }

    #[test]
    fn tabs_step_around_in_both_directions() {
        let tabs = ['a', 'b', 'c'];

        assert_eq!(stepped(&tabs, 'a', 1), 'b');
        assert_eq!(stepped(&tabs, 'c', 1), 'a');
        assert_eq!(stepped(&tabs, 'a', -1), 'c');
    }
}
