//! The promotion practices a plan takes up (#245, ADR 0041 decision 5),
//! read from its words, so that one a Program forbids never goes to the
//! producer and one nobody checked is asked about. Any mention counts, even
//! one that turns the practice down: a missed practice costs more than a
//! sentence written again.

use mascate_kernel::folded_words;

/// A way of promoting a producer may forbid. The caller translates its own
/// practices into these: this module does not know the Affiliate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanPractice {
    /// Ads on Google, Bing and other search engines.
    PaidSearch,
    /// Paid ads and boosted posts on the owner's social accounts.
    BoostedPosts,
    Email,
    /// A direct message or SMS nobody asked for.
    DirectMessage,
    /// Print, events, anything outside the internet.
    Offline,
    /// A link shortener in front of the affiliate link.
    Shortener,
}

/// Where the Program stands on a practice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanStanding {
    Allowed,
    Forbidden,
    /// Nobody checked: the producer is asked first.
    Unknown,
}

impl PlanPractice {
    pub const ALL: [PlanPractice; 6] = [
        PlanPractice::PaidSearch,
        PlanPractice::BoostedPosts,
        PlanPractice::Email,
        PlanPractice::DirectMessage,
        PlanPractice::Offline,
        PlanPractice::Shortener,
    ];

    /// As the writer and the owner read it in a sentence.
    pub fn name(self) -> &'static str {
        match self {
            PlanPractice::PaidSearch => "busca paga",
            PlanPractice::BoostedPosts => "anúncio ou post impulsionado nas redes",
            PlanPractice::Email => "e-mail",
            PlanPractice::DirectMessage => "mensagem direta ou SMS",
            PlanPractice::Offline => "divulgação fora da internet",
            PlanPractice::Shortener => "encurtador de link",
        }
    }

    /// The phrases that name it, folded; a word ending in `*` matches any
    /// word starting with the rest.
    fn phrases(self) -> &'static [&'static [&'static str]] {
        match self {
            PlanPractice::PaidSearch => &[
                &["GOOGLE", "ADS"],
                &["GOOGLE", "ADWORDS"],
                &["BING", "ADS"],
                &["MICROSOFT", "ADS"],
                &["YOUTUBE", "ADS"],
                &["BUSCA*", "PAGA*"],
                &["PESQUISA", "PAGA"],
                &["LINK*", "PATROCINADO*"],
                &["ANUNCI*", "NO", "GOOGLE"],
                &["ANUNCI*", "DO", "GOOGLE"],
                &["ANUNCI*", "NO", "BING"],
                &["ANUNCI*", "NA", "BUSCA"],
                &["ANUNCI*", "DE", "BUSCA"],
                &["CAMPANHA*", "NO", "GOOGLE"],
                &["CAMPANHA*", "DE", "BUSCA"],
            ],
            PlanPractice::BoostedPosts => &[
                &["IMPULSION*"],
                &["META", "ADS"],
                &["FACEBOOK", "ADS"],
                &["INSTAGRAM", "ADS"],
                &["TIKTOK", "ADS"],
                &["PINTEREST", "ADS"],
                &["ANUNCIO*", "NO", "INSTAGRAM"],
                &["ANUNCIO*", "NO", "FACEBOOK"],
                &["ANUNCIO*", "NO", "TIKTOK"],
                &["ANUNCIO*", "NO", "PINTEREST"],
                &["ANUNCIO*", "NA", "META"],
                &["ANUNCIO*", "NAS", "REDES"],
                &["POST*", "PATROCINADO*"],
                &["PUBLICAC*", "PATROCINADA*"],
                &["CONTEUDO*", "PATROCINADO*"],
            ],
            PlanPractice::Email => &[
                &["EMAIL*"],
                &["E", "MAIL"],
                &["E", "MAILS"],
                &["NEWSLETTER*"],
                &["MALA", "DIRETA"],
            ],
            PlanPractice::DirectMessage => &[
                &["MENSAGE*", "DIRETA*"],
                &["MENSAGE*", "PRIVADA*"],
                &["MENSAGE*", "NO", "PRIVADO"],
                &["NO", "PRIVADO"],
                &["SMS"],
                &["DM"],
                &["DMS"],
                &["DIRECT"],
                &["INBOX"],
                &["DISPARO*"],
                &["DISPARAR", "MENSAGE*"],
            ],
            PlanPractice::Offline => &[
                &["OFFLINE"],
                &["OFF", "LINE"],
                &["PANFLET*"],
                &["FOLHETO*"],
                &["CARTAZ*"],
                &["OUTDOOR*"],
                &["FLYER*"],
                &["IMPRESSOS"],
                &["PRESENCIA*"],
                &["BOCA", "A", "BOCA"],
            ],
            PlanPractice::Shortener => &[
                &["ENCURTA*"],
                &["LINK*", "CURTO*"],
                &["BIT", "LY"],
                &["TINYURL"],
            ],
        }
    }
}

/// Paid ads without saying where: search and social alike.
const PAID_ANYWHERE: &[&[&str]] = &[
    &["TRAFEGO", "PAGO"],
    &["MIDIA*", "PAGA*"],
    &["ANUNCIO*", "PAGO*"],
    &["CAMPANHA*", "PAGA*"],
];

/// Ads nothing else in the text places.
const ADS: &[&[&str]] = &[&["ANUNCIO*"], &["ADS"]];

fn names(words: &[String], phrases: &[&[&str]]) -> bool {
    phrases.iter().any(|phrase| {
        words.windows(phrase.len()).any(|run| {
            run.iter()
                .zip(phrase.iter())
                .all(|(word, asked)| match asked.strip_suffix('*') {
                    Some(start) => word.starts_with(start),
                    None => word == asked,
                })
        })
    })
}

/// Every practice `text` mentions, in [`PlanPractice::ALL`]'s order.
pub fn practices_in(text: &str) -> Vec<PlanPractice> {
    let words = folded_words(text);
    let paid = [PlanPractice::PaidSearch, PlanPractice::BoostedPosts];
    let placed = paid
        .iter()
        .any(|practice| names(&words, practice.phrases()));
    let anywhere = names(&words, PAID_ANYWHERE) || (!placed && names(&words, ADS));
    PlanPractice::ALL
        .into_iter()
        .filter(|practice| {
            names(&words, practice.phrases()) || (anywhere && paid.contains(practice))
        })
        .collect()
}
