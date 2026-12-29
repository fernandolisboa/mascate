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

/// A Platform's or an adapter's `why` inside a sentence that goes on. One
/// not in Portuguese goes to the error log: the sentence says what to do.
pub fn reason(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    if reads_as_portuguese(why) {
        return why.to_owned();
    }
    note("a reason kept off the screen", why);
    "a explicação está em Configurações › Registro de erros".into()
}

/// [`reason`] where only the Platform knows what is wrong, as a field of a
/// listing: its sentence is quoted as it came. A bare code, as
/// "forbidden", explains nothing and is not.
pub fn quoted_reason(why: &str) -> String {
    let said = why.trim().trim_end_matches('.');
    if reads_as_portuguese(said) || !said.contains(' ') {
        return reason(why);
    }
    format!("a resposta foi “{said}”")
}

/// Whether `text` has more of the small words of Portuguese, or its
/// accents, than of the small words of English. Words both languages write
/// alike, as "do" and "no", count for neither.
fn reads_as_portuguese(text: &str) -> bool {
    const PORTUGUESE: &[&str] = &[
        "ao", "com", "da", "das", "de", "dos", "e", "em", "foi", "na", "o", "ou", "para", "pela",
        "pelo", "por", "que", "se", "sem", "ser", "seu", "sua", "um", "uma",
    ];
    const ENGLISH: &[&str] = &[
        "and", "are", "be", "because", "by", "cannot", "error", "for", "from", "has", "have", "in",
        "is", "it", "not", "of", "on", "or", "than", "the", "this", "to", "was", "will", "with",
        "you", "your",
    ];
    let text = text.to_lowercase();
    let (mut portuguese, mut english) = (0, 0);
    for word in text.split(|letter: char| !letter.is_alphanumeric()) {
        if PORTUGUESE.contains(&word) || word.contains(|letter| "áâãàçéêíóôõú".contains(letter))
        {
            portuguese += 1;
        } else if ENGLISH.contains(&word) {
            english += 1;
        }
    }
    portuguese > english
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
    fn a_reason_in_portuguese_stays_and_any_other_goes_to_the_log() {
        for why in [
            "sem dizer o motivo",
            "Data inválida",
            "a pasta do canal não é uma pasta do Pinterest",
            "o Instagram só aceita foto em JPEG",
            "o Short.io respondeu 402",
        ] {
            assert_eq!(reason(&format!("{why}.")), why);
            assert_eq!(quoted_reason(why), why);
        }
        for why in [
            "forbidden",
            "invalid_grant",
            "Bad Request: chat not found",
            "Invalid Weight.",
            "Permission denied (os error 13)",
            "The attribute \"Coleção\" is required for category MLB1.",
            "You currently do not have access to the Shopee Affiliate Open API Platform",
        ] {
            assert!(reason(why).contains("Registro de erros"), "{why}");
        }
    }

    #[test]
    fn a_channel_s_sentence_in_english_is_quoted_and_a_bare_code_is_not() {
        let said = quoted_reason("The attributes [MODEL] are required.");
        assert_eq!(said, "a resposta foi “The attributes [MODEL] are required”");
        assert!(!quoted_reason("forbidden").contains("forbidden"));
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
