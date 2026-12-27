//! Compares one thing a producer asks for with the Promoter Profile (#244,
//! ADR 0041 decision 3). The words are the producer's, so the comparison
//! only answers what it can read whole: a word it does not know has to be
//! in the profile too, and anything it cannot place is said to be so,
//! never guessed.

use mascate_kernel::folded_words;

use crate::channels::ChannelKind;
use crate::promoter_profile::{ProfileChannel, PromoterProfile};

/// What the producer asks for is about. The caller translates its own
/// Requirement kinds into these: this module does not know the Affiliate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileAsk {
    /// A Promotion Channel or its audience.
    Channel,
    Experience,
    Results,
    PromotionPlan,
    ContentSample,
    Contact,
    Other,
}

/// What the profile answers to one ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    Covered(ProfileFact),
    Missing(Gap),
    CannotTell(Doubt),
}

/// The fact of the profile that covers an ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileFact {
    Channels(Vec<ProfileChannel>),
    Experience(String),
    Results(String),
}

/// What the profile lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    Experience,
    Results,
    /// No Promotion Channel at all.
    AnyChannel,
    /// No Promotion Channel on the network the producer names.
    ChannelOn(&'static str),
    /// The channel is there, and the profile says nothing of it.
    FactsOf(ProfileChannel),
    /// A sample needs a public address to be seen at.
    AddressOf(ProfileChannel),
    /// The largest audience is below the `minimum` asked.
    Audience {
        channel: ProfileChannel,
        minimum: u32,
    },
}

/// Why the profile can't tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doubt {
    /// The ask limits, forbids or counts something the app does not read.
    Wording,
    /// This fact is the closest, and the ask says more than it.
    SaysMore(ProfileFact),
    /// The profile does not say how many people the channel reaches.
    AudienceOf(ProfileChannel),
    /// The profile does not say what the channel posts.
    PostsOf(ProfileChannel),
    /// This channel of no known network may be the one asked for.
    NetworkOf(ProfileChannel),
    /// Several networks are named, only some are covered, and the ask does
    /// not say whether one is enough.
    SeveralNetworks(Vec<ProfileChannel>),
    /// A plan is written for each product, not in the profile.
    PerProduct,
    /// The owner handles it with the producer, outside the app.
    OutsideTheApp,
    /// An ask of no kind the profile answers.
    NoKind,
}

/// Compares what a producer asks, `text` as written and what it is about,
/// with `profile`.
pub fn compare(ask: ProfileAsk, text: &str, profile: &PromoterProfile) -> Coverage {
    let about = &profile.about;
    match ask {
        ProfileAsk::Channel => compare_channels(text, profile, Looking::Audience),
        ProfileAsk::ContentSample => compare_channels(text, profile, Looking::Sample),
        ProfileAsk::Experience => compare_text(
            text,
            EXPERIENCE_WORDS,
            &about.experience,
            ProfileFact::Experience,
            Gap::Experience,
        ),
        ProfileAsk::Results => compare_text(
            text,
            RESULT_WORDS,
            &about.results,
            ProfileFact::Results,
            Gap::Results,
        ),
        ProfileAsk::PromotionPlan => Coverage::CannotTell(Doubt::PerProduct),
        ProfileAsk::Contact => Coverage::CannotTell(Doubt::OutsideTheApp),
        ProfileAsk::Other => Coverage::CannotTell(Doubt::NoKind),
    }
}

/// Words of any ask that ask for nothing by themselves.
const FILLER: &[&str] = &[
    "A",
    "O",
    "AS",
    "OS",
    "UM",
    "UMA",
    "ALGUM",
    "ALGUMA",
    "DE",
    "DO",
    "DA",
    "DOS",
    "DAS",
    "NO",
    "NA",
    "NOS",
    "NAS",
    "EM",
    "COM",
    "E",
    "OU",
    "POR",
    "PARA",
    "QUE",
    "SEU",
    "SUA",
    "SEUS",
    "SUAS",
    "TER",
    "TENHA",
    "TENHAM",
    "TEM",
    "POSSUIR",
    "POSSUA",
    "SER",
    "SEJA",
    "PRECISA",
    "PRECISO",
    "NECESSARIO",
    "OBRIGATORIO",
    "EXIJO",
    "PECO",
    "QUERO",
    "ENVIAR",
    "ENVIE",
    "MANDAR",
    "MANDE",
    "MOSTRAR",
    "MOSTRE",
    "INFORMAR",
    "INFORME",
    "PELO",
    "MENOS",
    "MINIMO",
    "MINIMA",
    "MAIS",
    "PARTIR",
    "ACIMA",
    "SUPERIOR",
    "MAIOR",
];

const EXPERIENCE_WORDS: &[&str] = &[
    "EXPERIENCIA",
    "EXPERIENCIAS",
    "EXPERIENTE",
    "PREVIA",
    "ANTERIOR",
    "COMO",
    "AFILIADO",
    "AFILIADA",
    "AFILIADOS",
];

const RESULT_WORDS: &[&str] = &[
    "RESULTADO",
    "RESULTADOS",
    "PROVA",
    "PROVAS",
    "PRINT",
    "PRINTS",
    "COMPROVANTE",
    "COMPROVANTES",
    "COMPROVADO",
    "COMPROVADOS",
    "ANTERIOR",
    "ANTERIORES",
    "VENDA",
    "VENDAS",
    "COMO",
    "AFILIADO",
    "AFILIADA",
];

const CHANNEL_WORDS: &[&str] = &[
    "CANAL",
    "CANAIS",
    "PERFIL",
    "PERFIS",
    "PAGINA",
    "PAGINAS",
    "CONTA",
    "CONTAS",
    "GRUPO",
    "GRUPOS",
    "REDE",
    "REDES",
    "SOCIAL",
    "SOCIAIS",
    "DIVULGACAO",
    "PUBLICO",
    "PUBLICA",
    "ATIVO",
    "ATIVA",
    "ATIVOS",
    "ATIVAS",
    "PROPRIO",
    "PROPRIA",
];

const SAMPLE_WORDS: &[&str] = &[
    "AMOSTRA",
    "AMOSTRAS",
    "EXEMPLO",
    "EXEMPLOS",
    "CONTEUDO",
    "CONTEUDOS",
    "POST",
    "POSTS",
    "PUBLICACAO",
    "PUBLICACOES",
    "LINK",
    "LINKS",
];

/// People a channel reaches.
const AUDIENCE_WORDS: &[&str] = &[
    "SEGUIDOR",
    "SEGUIDORES",
    "SEGUIDORAS",
    "INSCRITO",
    "INSCRITOS",
    "MEMBRO",
    "MEMBROS",
    "PARTICIPANTE",
    "PARTICIPANTES",
    "ASSINANTE",
    "ASSINANTES",
    "LEITORES",
    "PESSOAS",
    "AUDIENCIA",
];

/// What may stand between a number and the people it counts: "5 mil ou mais
/// seguidores", "audiência mínima de 5 mil".
const NUMBER_LINKS: &[&str] = &[
    "DE", "DOS", "OU", "MAIS", "MINIMO", "MINIMA", "NO", "PELO", "MENOS", "COM", "A", "PARTIR",
    "ACIMA", "SUPERIOR", "MAIOR", "QUE",
];

/// Words that turn an ask around or add up channels, which the app does not
/// work out.
const TURNS_AROUND: &[&str] = &[
    "NAO", "NEM", "SEM", "NUNCA", "NADA", "PROIBIDO", "PROIBIDA", "EXCETO", "MAXIMO", "MAXIMA",
    "ATE", "ABAIXO", "MENOR", "INFERIOR", "SOMA", "SOMANDO", "SOMADOS", "SOMADAS", "TOTAL",
];

/// Paid ads are not a channel with an audience.
const ADS: &[&str] = &[
    "ADS", "ANUNCIO", "ANUNCIOS", "TRAFEGO", "PAGO", "PAGOS", "PAGA",
];

/// A network a producer can name.
struct Network {
    name: &'static str,
    words: &'static [&'static str],
    /// The kind its channels have; without one, a channel of kind Other
    /// that names the network.
    kind: Option<ChannelKind>,
}

const NETWORKS: &[Network] = &[
    Network {
        name: "Instagram",
        words: &["INSTAGRAM", "INSTA"],
        kind: Some(ChannelKind::Instagram),
    },
    Network {
        name: "TikTok",
        words: &["TIKTOK", "TIK", "TOK"],
        kind: Some(ChannelKind::TikTok),
    },
    Network {
        name: "Telegram",
        words: &["TELEGRAM"],
        kind: Some(ChannelKind::TelegramChannel),
    },
    Network {
        name: "WhatsApp",
        words: &["WHATSAPP", "WHATS", "ZAP"],
        kind: Some(ChannelKind::WhatsAppGroup),
    },
    Network {
        name: "Pinterest",
        words: &["PINTEREST"],
        kind: Some(ChannelKind::Pinterest),
    },
    Network {
        name: "YouTube",
        words: &["YOUTUBE", "YOUTU"],
        kind: None,
    },
    Network {
        name: "Facebook",
        words: &["FACEBOOK"],
        kind: None,
    },
    Network {
        name: "blog ou site",
        words: &["BLOG", "SITE", "WEBSITE"],
        kind: None,
    },
    Network {
        name: "Twitter",
        words: &["TWITTER"],
        kind: None,
    },
    Network {
        name: "LinkedIn",
        words: &["LINKEDIN"],
        kind: None,
    },
    Network {
        name: "Kwai",
        words: &["KWAI"],
        kind: None,
    },
    Network {
        name: "Discord",
        words: &["DISCORD"],
        kind: None,
    },
    Network {
        name: "Twitch",
        words: &["TWITCH"],
        kind: None,
    },
    Network {
        name: "podcast",
        words: &["PODCAST"],
        kind: None,
    },
];

impl Network {
    fn named_in(&self, words: &[String]) -> bool {
        words.iter().any(|word| self.words.contains(&word.as_str()))
    }

    fn has(&self, channel: &ProfileChannel) -> bool {
        match self.kind {
            Some(kind) => channel.kind == kind,
            None => channel.kind == ChannelKind::Other && self.named_in(&own_words(channel)),
        }
    }
}

/// What a channel calls itself: its name and its address.
fn own_words(channel: &ProfileChannel) -> Vec<String> {
    folded_words(&format!("{} {}", channel.name, channel.facts.address))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    /// `None` when it is not a plain count: "5%", "30dias", "1,234".
    Number(Option<u32>),
}

impl Token {
    fn is_one_of(&self, words: &[&str]) -> bool {
        matches!(self, Token::Word(word) if words.contains(&word.as_str()))
    }
}

/// The words of `text`, folded, and its numbers as Brazilians write them:
/// "5.000", "5 mil", "10k", "1,5 mil".
fn tokens(text: &str) -> Vec<Token> {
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
            tokens.push(Token::Number(
                times
                    .filter(|_| !percent)
                    .and_then(|times| quantity(&digits, times)),
            ));
            at = next;
        } else if chars[at].is_alphabetic() {
            let end = word_at(at);
            tokens.push(Token::Word(folded(at, end)));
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

fn turns_around(tokens: &[Token]) -> bool {
    tokens.iter().enumerate().any(|(at, token)| {
        token.is_one_of(TURNS_AROUND)
            // "menos de 5 mil", never "pelo menos 5 mil".
            || (token.is_one_of(&["MENOS"])
                && !at
                    .checked_sub(1)
                    .is_some_and(|before| tokens[before].is_one_of(&["PELO", "AO"])))
    })
}

/// The words of the ask that `known` lists do not explain.
fn unexplained(tokens: &[Token], known: &[&[&str]]) -> Vec<String> {
    tokens
        .iter()
        .filter_map(|token| match token {
            Token::Word(word) if !known.iter().any(|words| words.contains(&word.as_str())) => {
                Some(word.clone())
            }
            _ => None,
        })
        .collect()
}

/// Whether every word of `rest` is said in `facts` too.
fn said_in(rest: &[String], facts: &str) -> bool {
    let said = folded_words(facts);
    rest.iter().all(|word| said.contains(word))
}

fn compare_text(
    text: &str,
    known: &[&str],
    fact: &str,
    cover: fn(String) -> ProfileFact,
    gap: Gap,
) -> Coverage {
    let asked = tokens(text);
    if turns_around(&asked) {
        return Coverage::CannotTell(Doubt::Wording);
    }
    if fact.is_empty() {
        return Coverage::Missing(gap);
    }
    let counts = asked.iter().any(|token| matches!(token, Token::Number(_)));
    let fact_covers = !counts && said_in(&unexplained(&asked, &[FILLER, known]), fact);
    let fact = cover(fact.to_owned());
    if fact_covers {
        Coverage::Covered(fact)
    } else {
        Coverage::CannotTell(Doubt::SaysMore(fact))
    }
}

/// What a channel is asked to have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Looking {
    /// To be there, with the people asked for.
    Audience,
    /// To show what the owner posts.
    Sample,
}

/// The least audience asked: `Ok(None)` when none is, `Err` when a number
/// is there and does not count people in a way the app reads.
fn minimum_audience(tokens: &[Token]) -> Result<Option<u32>, ()> {
    let numbers: Vec<(usize, Option<u32>)> = tokens
        .iter()
        .enumerate()
        .filter_map(|(at, token)| match token {
            Token::Number(number) => Some((at, *number)),
            Token::Word(_) => None,
        })
        .collect();
    let (at, number) = match numbers.as_slice() {
        [] => {
            let people = tokens.iter().any(|token| token.is_one_of(AUDIENCE_WORDS));
            return Ok(people.then_some(1));
        }
        [(at, Some(number))] => (*at, *number),
        _ => return Err(()),
    };
    let counts_people = |mut around: Box<dyn Iterator<Item = &Token> + '_>| {
        around
            .find(|token| !token.is_one_of(NUMBER_LINKS))
            .is_some_and(|token| token.is_one_of(AUDIENCE_WORDS) || token.is_one_of(&["PUBLICO"]))
    };
    if !counts_people(Box::new(tokens[at + 1..].iter()))
        && !counts_people(Box::new(tokens[..at].iter().rev()))
    {
        return Err(());
    }
    // "mais de 5 mil" leaves 5 mil out.
    let above = at >= 2
        && tokens[at - 1].is_one_of(&["DE", "DOS", "A", "QUE"])
        && tokens[at - 2].is_one_of(&["MAIS", "ACIMA", "SUPERIOR", "MAIOR"]);
    if above {
        number.checked_add(1).map(Some).ok_or(())
    } else {
        Ok(Some(number))
    }
}

fn compare_channels(text: &str, profile: &PromoterProfile, looking: Looking) -> Coverage {
    let asked = tokens(text);
    if turns_around(&asked) || asked.iter().any(|token| token.is_one_of(ADS)) {
        return Coverage::CannotTell(Doubt::Wording);
    }
    let Ok(minimum) = minimum_audience(&asked) else {
        return Coverage::CannotTell(Doubt::Wording);
    };
    let mut known = vec![FILLER, CHANNEL_WORDS, AUDIENCE_WORDS];
    if looking == Looking::Sample {
        known.push(SAMPLE_WORDS);
    }
    known.extend(NETWORKS.iter().map(|network| network.words));
    let ask = ChannelAsk {
        looking,
        minimum,
        rest: unexplained(&asked, &known),
        niches: profile.about.niches.join(" "),
    };
    let channels: Vec<&ProfileChannel> = profile
        .channels
        .iter()
        .filter(|channel| {
            !matches!(
                channel.kind,
                ChannelKind::PaidSearch | ChannelKind::PaidSocial
            )
        })
        .collect();
    let named: Vec<&Network> = NETWORKS
        .iter()
        .filter(|network| asked.iter().any(|token| token.is_one_of(network.words)))
        .collect();
    if named.is_empty() {
        // Without a network, a word nothing explains may be one the app
        // does not know.
        return match ask.answer(&channels, Gap::AnyChannel) {
            Coverage::Missing(Gap::AnyChannel) => Coverage::Missing(Gap::AnyChannel),
            Coverage::Missing(_) if !ask.rest.is_empty() => Coverage::CannotTell(Doubt::Wording),
            answer => answer,
        };
    }
    let answers = named
        .iter()
        .map(|network| on_network(network, &ask, &channels))
        .collect();
    together(answers, joined(&asked))
}

struct ChannelAsk {
    looking: Looking,
    minimum: Option<u32>,
    /// What the ask says beyond the channel and its audience.
    rest: Vec<String>,
    niches: String,
}

impl ChannelAsk {
    /// Whether the profile says of `channel` everything else asked.
    fn says_the_rest(&self, channel: &ProfileChannel) -> bool {
        said_in(
            &self.rest,
            &format!(
                "{} {} {} {}",
                channel.name, channel.facts.address, channel.facts.posts, self.niches
            ),
        )
    }

    /// The answer of `channels`, any of which is enough; `none` when there
    /// is no channel.
    fn answer(&self, channels: &[&ProfileChannel], none: Gap) -> Coverage {
        let Some(first) = channels.first() else {
            return Coverage::Missing(none);
        };
        if channels.iter().all(|channel| channel.facts.is_empty()) {
            return Coverage::Missing(Gap::FactsOf((*first).clone()));
        }
        let size = |channel: &ProfileChannel| channel.facts.audience.map(|audience| audience.size);
        let mut enough: Vec<&ProfileChannel> = channels
            .iter()
            .copied()
            .filter(|channel| !channel.facts.is_empty())
            .filter(|channel| match self.minimum {
                Some(minimum) => size(channel).is_some_and(|size| size >= minimum),
                None => true,
            })
            .collect();
        enough.sort_by_key(|channel| std::cmp::Reverse(size(channel)));
        if enough.is_empty() {
            if let Some(unknown) = channels.iter().find(|channel| size(channel).is_none()) {
                return Coverage::CannotTell(Doubt::AudienceOf((*unknown).clone()));
            }
            let largest = channels
                .iter()
                .max_by_key(|channel| size(channel))
                .unwrap_or(first);
            return Coverage::Missing(Gap::Audience {
                channel: (*largest).clone(),
                minimum: self.minimum.unwrap_or_default(),
            });
        }
        if self.looking == Looking::Sample {
            let addressed: Vec<&ProfileChannel> = enough
                .iter()
                .copied()
                .filter(|channel| !channel.facts.address.is_empty())
                .collect();
            let Some(shown) = addressed.first() else {
                return Coverage::Missing(Gap::AddressOf(enough[0].clone()));
            };
            enough = addressed
                .iter()
                .copied()
                .filter(|channel| !channel.facts.posts.is_empty())
                .collect();
            if enough.is_empty() {
                return Coverage::CannotTell(Doubt::PostsOf((*shown).clone()));
            }
        }
        match enough.iter().find(|channel| self.says_the_rest(channel)) {
            Some(covering) => Coverage::Covered(ProfileFact::Channels(vec![(*covering).clone()])),
            None => Coverage::CannotTell(Doubt::SaysMore(ProfileFact::Channels(vec![
                enough[0].clone(),
            ]))),
        }
    }
}

fn on_network(network: &Network, ask: &ChannelAsk, channels: &[&ProfileChannel]) -> Coverage {
    let there: Vec<&ProfileChannel> = channels
        .iter()
        .copied()
        .filter(|channel| network.has(channel))
        .collect();
    if there.is_empty() && network.kind.is_none() {
        let unplaced = channels.iter().find(|channel| {
            channel.kind == ChannelKind::Other
                && !NETWORKS.iter().any(|network| network.has(channel))
        });
        if let Some(unplaced) = unplaced {
            return Coverage::CannotTell(Doubt::NetworkOf((*unplaced).clone()));
        }
    }
    ask.answer(&there, Gap::ChannelOn(network.name))
}

/// How an ask joins the networks it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Joined {
    /// "Instagram e TikTok".
    Every,
    /// "Instagram ou TikTok".
    Either,
    /// "Instagram, TikTok", "Instagram/TikTok".
    Unclear,
}

fn joined(tokens: &[Token]) -> Joined {
    let named = |token: &Token| {
        NETWORKS
            .iter()
            .any(|network| token.is_one_of(network.words))
    };
    let (Some(first), Some(last)) = (
        tokens.iter().position(named),
        tokens.iter().rposition(named),
    ) else {
        return Joined::Unclear;
    };
    let between = &tokens[first..=last];
    let every = between.iter().any(|token| token.is_one_of(&["E"]));
    // "5 mil ou mais" joins no networks.
    let either = between
        .windows(2)
        .any(|pair| pair[0].is_one_of(&["OU"]) && !pair[1].is_one_of(&["MAIS"]));
    match (every, either) {
        (true, false) => Joined::Every,
        (false, true) => Joined::Either,
        _ => Joined::Unclear,
    }
}

/// One answer for the networks an ask names.
fn together(mut answers: Vec<Coverage>, joined: Joined) -> Coverage {
    if answers.len() == 1 {
        return answers.remove(0);
    }
    let mut covering = Vec::new();
    let mut missing = None;
    let mut doubt = None;
    for answer in answers {
        match answer {
            Coverage::Covered(ProfileFact::Channels(channels)) => covering.extend(channels),
            Coverage::Missing(_) => missing = missing.or(Some(answer)),
            _ => doubt = doubt.or(Some(answer)),
        }
    }
    let covered = |channels| Coverage::Covered(ProfileFact::Channels(channels));
    match (joined, missing, doubt) {
        (_, None, None) => covered(covering),
        (Joined::Either, _, _) if !covering.is_empty() => covered(covering),
        (Joined::Either, _, Some(doubt)) => doubt,
        (Joined::Every, Some(missing), _) => missing,
        (Joined::Unclear, Some(_), _) if !covering.is_empty() => {
            Coverage::CannotTell(Doubt::SeveralNetworks(covering))
        }
        (_, _, Some(doubt)) => doubt,
        (_, Some(missing), None) => missing,
    }
}
