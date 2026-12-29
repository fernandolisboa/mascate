//! How a failure reads on screen (#254): in Portuguese, saying what to do.
//! The technical reason, which often comes in English from a library or a
//! Platform's status code, goes to the error log instead.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const DETAILS: &str = "O detalhe técnico está em Configurações › Registro de erros.";

/// The same reason enters the log once in this long: a text may be worked
/// out again at every paint, and a channel that is down fails every call
/// the same way.
const LOGGED_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);

/// A call that never got an answer to use from `whom`, as "a Amazon".
pub fn unreachable(whom: &str, why: impl Display) -> String {
    note(&format!("no usable answer from {whom}"), why);
    format!(
        "Não consegui falar com {whom} agora. Confira a internet e tente de novo em alguns \
         minutos. {DETAILS}"
    )
}

/// The app's own failure at `what`, as "Não consegui ler os pedidos".
pub fn technical(what: &str, why: impl Display) -> String {
    note(what, why);
    format!("{what}. Tente de novo; se continuar, feche e abra o app. {DETAILS}")
}

/// Values in more than one currency, which are never added up.
pub fn mixed_currencies(what: &str) -> String {
    format!("Há {what} em moedas diferentes, e o app não soma nem converte moedas.")
}

/// A Platform's or an adapter's `why` inside a sentence that goes on.
pub fn reason(why: &str) -> &str {
    why.trim().trim_end_matches('.')
}

/// Keeps a technical reason in the error log, for a text that says less.
pub fn note(what: &str, why: impl Display) {
    let line = format!("{what}: {why}");
    static LOGGED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let mut logged = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
    if is_news(logged.get_or_insert_default(), &line, Instant::now()) {
        mascate_platform::log_error!("{line}");
    }
}

/// Whether `line` is not in `logged` yet, or only from too long ago; it is
/// from now on.
fn is_news(logged: &mut HashMap<String, Instant>, line: &str, now: Instant) -> bool {
    logged.retain(|_, at| now.duration_since(*at) < LOGGED_AGAIN_AFTER);
    if logged.contains_key(line) {
        return false;
    }
    logged.insert(line.to_owned(), now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_technical_reason_stays_off_the_screen() {
        let why = "Amazon answered 500 when renewing the login";
        for text in [
            unreachable("a Amazon", why),
            technical("Não consegui ler os pedidos", why),
        ] {
            assert!(!text.contains("answered"), "{text}");
            assert!(text.contains("ente de novo"), "{text}");
            assert!(text.contains("Registro de erros"), "{text}");
        }
    }

    #[test]
    fn the_same_reason_is_logged_again_only_after_a_while() {
        let mut logged = HashMap::new();
        let start = Instant::now();

        assert!(is_news(&mut logged, "down", start));
        assert!(!is_news(
            &mut logged,
            "down",
            start + Duration::from_secs(1)
        ));
        assert!(is_news(&mut logged, "other", start));
        assert!(is_news(&mut logged, "down", start + LOGGED_AGAIN_AFTER));
    }
}
