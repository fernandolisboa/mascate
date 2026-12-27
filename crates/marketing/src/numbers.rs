//! Numbers as Brazilians write them, in digits or in words: read as counts
//! of people for the comparison with the Promoter Profile (#244), and as
//! the numbers a written text states, so that none goes out without a fact
//! behind it (#245).

use mascate_kernel::folded_words;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token {
    Word(String),
    /// `None` when it is not a plain count: "5%", "30dias", "1,234".
    Number(Option<u32>),
}

impl Token {
    pub(crate) fn is_one_of(&self, words: &[&str]) -> bool {
        matches!(self, Token::Word(word) if words.contains(&word.as_str()))
    }
}

/// The words of `text`, folded, and its numbers as Brazilians write them:
/// "5.000", "5 mil", "10k", "1,5 mil".
pub(crate) fn tokens(text: &str) -> Vec<Token> {
    written_tokens(text)
        .into_iter()
        .map(|(token, _)| token)
        .collect()
}

/// The same, each with its digits as written when it is a number.
fn written_tokens(text: &str) -> Vec<(Token, String)> {
    let chars: Vec<char> = text.chars().collect();
    let run = |from: usize, is: &dyn Fn(usize) -> bool| {
        (from..chars.len())
            .find(|at| !is(*at))
            .unwrap_or(chars.len())
    };
    let word_at = |from: usize| run(from, &|at| chars[at].is_alphabetic());
    let folded =
        |from: usize, to: usize| folded_words(&chars[from..to].iter().collect::<String>()).concat();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at].is_ascii_digit() {
            let end = run(at, &|at| {
                chars[at].is_ascii_digit()
                    || (matches!(chars[at], '.' | ',')
                        && chars.get(at + 1).is_some_and(char::is_ascii_digit))
            });
            let digits: String = chars[at..end].iter().collect();
            let attached = word_at(end);
            let spaced = run(end, &|at| chars[at].is_whitespace());
            let spaced_end = word_at(spaced);
            let (times, next) = if attached > end {
                (scale(&folded(end, attached)), attached)
            } else {
                match scale(&folded(spaced, spaced_end)) {
                    Some(times) => (Some(times), spaced_end),
                    None => (Some(1), end),
                }
            };
            let percent = chars.get(spaced) == Some(&'%');
            let read = times
                .filter(|_| !percent)
                .and_then(|times| quantity(&digits, times));
            let written = if percent {
                format!("{digits}%")
            } else {
                digits
            };
            tokens.push((Token::Number(read), written));
            at = next;
        } else if chars[at].is_alphabetic() {
            let end = word_at(at);
            tokens.push((Token::Word(folded(at, end)), String::new()));
            at = end;
        } else {
            at += 1;
        }
    }
    tokens
}

/// A count of people as the owner types it, read as a producer's: "5.200",
/// "5 mil". `None` when it is anything else.
pub fn typed_people(text: &str) -> Option<u32> {
    match tokens(text).as_slice() {
        [Token::Number(people)] => *people,
        _ => None,
    }
}

/// What a word after a number multiplies it by.
fn scale(word: &str) -> Option<u32> {
    match word {
        "K" | "MIL" => Some(1_000),
        "MI" | "MILHAO" | "MILHOES" => Some(1_000_000),
        _ => None,
    }
}

/// `digits` times `times`: dots group thousands, and a comma, or a dot not
/// before three digits, starts the decimals. `None` when it is not whole or
/// could be read two ways.
fn quantity(digits: &str, times: u32) -> Option<u32> {
    let parts: Vec<&str> = digits.split(['.', ',']).collect();
    let (whole, decimals) = match parts.as_slice() {
        [whole] => ((*whole).to_owned(), ""),
        [first, groups @ ..]
            if !digits.contains(',')
                && first.len() <= 3
                && groups.iter().all(|group| group.len() == 3) =>
        {
            if times > 1 {
                return None;
            }
            (parts.concat(), "")
        }
        [whole, decimals] if decimals.len() < 3 && times > 1 => ((*whole).to_owned(), *decimals),
        _ => return None,
    };
    let whole = whole.parse::<u64>().ok()?.checked_mul(times.into())?;
    let part = if decimals.is_empty() {
        0
    } else {
        // Under a thousand decimals, and `times` is at least a thousand.
        decimals.parse::<u64>().ok()? * u64::from(times) / 10_u64.pow(decimals.len() as u32)
    };
    u32::try_from(whole.checked_add(part)?).ok()
}

/// A number a text states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatedNumber {
    /// The same for every way of writing the number: "5 mil", "5.000" and
    /// "cinco mil".
    pub(crate) value: String,
    /// As the reader finds it in the text, or close to it.
    pub(crate) written: String,
}

/// Every number `text` states, in digits or in words, and the words that
/// only suggest a large one, as in "milhares de seguidores". "Um" and "uma"
/// are articles, and the number that opens an item of a list only counts
/// the items.
pub(crate) fn numbers_in(text: &str) -> Vec<StatedNumber> {
    text.lines()
        .flat_map(|line| numbers_in_line(without_item_number(line)))
        .collect()
}

fn numbers_in_line(line: &str) -> Vec<StatedNumber> {
    let tokens = written_tokens(line);
    let word = |at: usize| match tokens.get(at) {
        Some((Token::Word(word), _)) => Some(word.as_str()),
        _ => None,
    };
    let percent_at = |at: usize| word(at) == Some("POR") && word(at + 1) == Some("CENTO");
    let mut found = Vec::new();
    let mut at = 0;
    while let Some((token, digits)) = tokens.get(at) {
        let (value, written, next) = match token {
            Token::Number(Some(number)) => (number.to_string(), number.to_string(), at + 1),
            Token::Number(None) => (plain(digits), digits.clone(), at + 1),
            Token::Word(_) if percent_at(at) => {
                at += 2;
                continue;
            }
            Token::Word(first) => match spelled_at(&word, at) {
                Some((number, next)) => {
                    let words: Vec<String> = (at..next)
                        .filter_map(&word)
                        .map(str::to_lowercase)
                        .collect();
                    (number.to_string(), words.join(" "), next)
                }
                None if VAGUE.contains(&first.as_str()) => {
                    (first.clone(), first.to_lowercase(), at + 1)
                }
                None => {
                    at += 1;
                    continue;
                }
            },
        };
        let percent = percent_at(next) && !value.ends_with('%');
        found.push(if percent {
            StatedNumber {
                value: format!("{value}%"),
                written: format!("{written} por cento"),
            }
        } else {
            StatedNumber { value, written }
        });
        at = next;
    }
    found
}

/// `line` without the "1." or "2)" that opens an item of a list.
fn without_item_number(line: &str) -> &str {
    let line = line.trim_start();
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = &line[digits..];
    if (1..=2).contains(&digits) && (rest.starts_with(". ") || rest.starts_with(") ")) {
        &rest[2..]
    } else {
        line
    }
}

/// `1.500,00` and `1500` are the same amount.
fn plain(digits: &str) -> String {
    if digits.contains(',') {
        let digits = digits.replace('.', "");
        digits
            .strip_suffix(",00")
            .map_or(digits.clone(), str::to_owned)
    } else {
        digits.to_owned()
    }
}

/// Words that suggest a large number without saying which.
const VAGUE: &[&str] = &[
    "DEZENA", "DEZENAS", "CENTENA", "CENTENAS", "MILHAR", "MILHARES", "MILHOES", "BILHAO",
    "BILHOES",
];

const SPELLED: &[(&str, u64)] = &[
    ("DOIS", 2),
    ("DUAS", 2),
    ("TRES", 3),
    ("QUATRO", 4),
    ("CINCO", 5),
    ("SEIS", 6),
    ("SETE", 7),
    ("OITO", 8),
    ("NOVE", 9),
    ("DEZ", 10),
    ("ONZE", 11),
    ("DOZE", 12),
    ("TREZE", 13),
    ("QUATORZE", 14),
    ("CATORZE", 14),
    ("QUINZE", 15),
    ("DEZESSEIS", 16),
    ("DEZESSETE", 17),
    ("DEZOITO", 18),
    ("DEZENOVE", 19),
    ("VINTE", 20),
    ("TRINTA", 30),
    ("QUARENTA", 40),
    ("CINQUENTA", 50),
    ("SESSENTA", 60),
    ("SETENTA", 70),
    ("OITENTA", 80),
    ("NOVENTA", 90),
    ("CEM", 100),
    ("CENTO", 100),
    ("DUZENTOS", 200),
    ("DUZENTAS", 200),
    ("TREZENTOS", 300),
    ("TREZENTAS", 300),
    ("QUATROCENTOS", 400),
    ("QUATROCENTAS", 400),
    ("QUINHENTOS", 500),
    ("QUINHENTAS", 500),
    ("SEISCENTOS", 600),
    ("SEISCENTAS", 600),
    ("SETECENTOS", 700),
    ("SETECENTAS", 700),
    ("OITOCENTOS", 800),
    ("OITOCENTAS", 800),
    ("NOVECENTOS", 900),
    ("NOVECENTAS", 900),
];

/// The number spelled out from the word `from` on, as in "cinco mil e
/// duzentos", with the place after it.
fn spelled_at<'a>(word: &impl Fn(usize) -> Option<&'a str>, from: usize) -> Option<(u64, usize)> {
    let units = |at: usize| {
        word(at).and_then(|word| {
            SPELLED
                .iter()
                .find(|(spelled, _)| *spelled == word)
                .map(|(_, value)| *value)
        })
    };
    let (mut total, mut part, mut end) = (0, 0, from);
    loop {
        // "e" joins the parts of a number: "vinte e um", "mil e duzentos".
        let joined = end > from && word(end) == Some("E");
        let at = end + usize::from(joined);
        if let Some(times) = word(at).and_then(scale).filter(|_| !joined) {
            if part == 0 && (total > 0 || word(at) == Some("MILHOES")) {
                break;
            }
            total += part.max(1) * u64::from(times);
            part = 0;
        } else {
            let one = joined && matches!(word(at), Some("UM" | "UMA"));
            let Some(value) = units(at).or(one.then_some(1)) else {
                break;
            };
            let fits = match part {
                0 => end == from || total > value,
                // "vinte e cinco", never "dois e três" nor "dez e cinco".
                part => {
                    joined && part >= 20 && part % 10 == 0 && value < part && {
                        let hundreds = part % 100 == 0;
                        if hundreds { value < 100 } else { value < 10 }
                    }
                }
            };
            if !fits {
                break;
            }
            part += value;
        }
        end = at + 1;
    }
    (end > from).then_some((total + part, end))
}
