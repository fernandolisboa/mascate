//! How far each product the owner promotes got: the steps of the Passo a
//! passo and which one is next (ADR 0037).

use std::collections::HashSet;

use mascate_affiliate::{AffiliateLink, Commission, CommissionStatus, Program, ProgramAffiliation};
use mascate_kernel::{RecordId, channel_day};
use mascate_marketing::{ChannelKind, OfferPost, PostStatus, PromotionChannel, PromotionSpend};

/// Where a product is on its way from the Program to the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Pick or add the Program, and review the producer's rules.
    Product,
    /// Becoming an affiliate, on a Platform with an affiliate market: at
    /// once, or once the producer approves.
    Affiliation,
    /// The Affiliate Link on a Promotion Channel, and its Short Link.
    Link,
    /// An Offer Post, or the text and link to paste in an ad.
    Promote,
    /// What a paid channel spent.
    Spend,
    /// Clicks, sales, earned, spend, profit and ROAS.
    Result,
}

impl Step {
    const ALL: [Step; 6] = [
        Step::Product,
        Step::Affiliation,
        Step::Link,
        Step::Promote,
        Step::Spend,
        Step::Result,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Step::Product => "Produto",
            Step::Affiliation => "Afiliação",
            Step::Link => "Link",
            Step::Promote => "Divulgar",
            Step::Spend => "Gasto",
            Step::Result => "Resultado",
        }
    }

    /// The steps a product goes through: only a `paid` channel has a spend
    /// to record, and only on an affiliate `market` a producer takes
    /// affiliates.
    pub fn path(market: bool, paid: bool) -> Vec<Step> {
        Self::ALL
            .into_iter()
            .filter(|step| match step {
                Step::Affiliation => market,
                Step::Spend => paid,
                Step::Product | Step::Link | Step::Promote | Step::Result => true,
            })
            .collect()
    }
}

/// What the modules hold of a product.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// The owner is not its affiliate yet.
    pub awaiting_affiliation: bool,
    /// It has a live Affiliate Link.
    pub linked: bool,
    /// A post of one of its links was copied, scheduled or published.
    pub posted: bool,
    /// One of its links is on a paid channel.
    pub paid: bool,
    /// A paid channel of its links spent since the link was created.
    pub spent: bool,
    /// A sale came in through its links since the first was created.
    pub sold: bool,
}

impl Progress {
    /// The step the product is at: the first one with nothing done. A sale
    /// shows it was promoted, and a paid channel's spend that its ad runs.
    pub fn step(self) -> Step {
        if !self.linked {
            return if self.awaiting_affiliation {
                Step::Affiliation
            } else {
                Step::Link
            };
        }
        let promoted = self.posted || self.sold;
        match (self.paid, self.spent) {
            (true, false) if promoted => Step::Spend,
            (true, true) => Step::Result,
            _ if promoted => Step::Result,
            _ => Step::Promote,
        }
    }
}

/// A product on its way, as the modules hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Underway {
    pub program: Program,
    /// As the Platform names it.
    pub product: String,
    /// Its live Affiliate Links, one per channel.
    pub links: Vec<AffiliateLink>,
    pub progress: Progress,
}

/// What the Affiliate and the Marketing hold that tells each product's step.
#[derive(Debug, Clone, Default)]
pub struct Held {
    pub programs: Vec<Program>,
    /// Where the owner stands with each Program.
    pub affiliations: Vec<ProgramAffiliation>,
    pub links: Vec<AffiliateLink>,
    pub posts: Vec<OfferPost>,
    pub channels: Vec<PromotionChannel>,
    /// The spends of the channels the links are on.
    pub spends: Vec<PromotionSpend>,
    /// The Commissions sold since the first link was created.
    pub commissions: Vec<Commission>,
}

impl Held {
    pub(super) fn affiliation(&self, program: RecordId) -> Option<&ProgramAffiliation> {
        self.affiliations
            .iter()
            .find(|affiliation| affiliation.program == program)
    }

    pub(super) fn awaits_affiliation(&self, program: RecordId) -> bool {
        self.affiliation(program)
            .is_some_and(|affiliation| affiliation.awaited)
    }
}

/// Whether a channel of `kind` is paid for, so its spend is recorded.
pub fn paid(kind: ChannelKind) -> bool {
    matches!(kind, ChannelKind::PaidSearch | ChannelKind::PaidSocial)
}

/// Whether `post` went or will go out: copied to share by hand, or
/// confirmed to a destination.
fn promotes(post: &OfferPost) -> bool {
    post.copied_at.is_some()
        || matches!(
            post.status,
            PostStatus::Scheduled
                | PostStatus::Late
                | PostStatus::PriceExpired
                | PostStatus::Sending
                | PostStatus::Sent
                | PostStatus::Unconfirmed
        )
}

/// Every product with an Affiliate Link, and every product added with its
/// Program and no link yet, by Platform, Program and product, with what
/// the modules hold of it.
pub fn underway(held: &Held) -> Vec<Underway> {
    let mut products: Vec<Underway> = Vec::new();
    for program in &held.programs {
        let mut named: Vec<String> = Vec::new();
        for link in held
            .links
            .iter()
            .filter(|link| link.program.id == program.id)
        {
            if !named.contains(&link.product) {
                named.push(link.product.clone());
            }
        }
        if let Some(product) = program.product.as_ref().map(|product| product.trim())
            && !product.is_empty()
            && !named.iter().any(|named| named == product)
        {
            named.push(product.to_owned());
        }
        named.sort();
        for product in named {
            let links: Vec<AffiliateLink> = held
                .links
                .iter()
                .filter(|link| link.program.id == program.id && link.product == product)
                .cloned()
                .collect();
            let progress = progress_of(program, &product, &links, held);
            products.push(Underway {
                program: program.clone(),
                product,
                links,
                progress,
            });
        }
    }
    products
}

fn progress_of(program: &Program, product: &str, links: &[AffiliateLink], held: &Held) -> Progress {
    let kind = |link: &AffiliateLink| {
        held.channels
            .iter()
            .find(|channel| channel.id == link.channel)
            .map(|channel| channel.kind)
    };
    let paid_links: Vec<&AffiliateLink> = links
        .iter()
        .filter(|link| kind(link).is_some_and(paid))
        .collect();
    let ids: HashSet<RecordId> = links.iter().map(|link| link.id).collect();
    let first_link = links.iter().map(|link| link.created_at).min();
    Progress {
        awaiting_affiliation: held.awaits_affiliation(program.id),
        linked: !links.is_empty(),
        posted: held
            .posts
            .iter()
            .any(|post| ids.contains(&post.draft.facts.link_id) && promotes(post)),
        paid: !paid_links.is_empty(),
        spent: paid_links.iter().any(|link| {
            held.spends.iter().any(|spend| {
                spend.channel == link.channel && spend.last_day >= channel_day(link.created_at)
            })
        }),
        sold: first_link.is_some_and(|first| {
            held.commissions.iter().any(|commission| {
                commission.status != CommissionStatus::Cancelled
                    && commission.sold_at >= first
                    && (commission.link.is_some_and(|link| ids.contains(&link))
                        || (commission.program == program.id
                            && commission.product.trim() == product))
            })
        }),
    }
}

/// "Passo 3 de 4 · Divulgar".
pub fn step_text(step: Step, market: bool, paid: bool) -> String {
    let path = Step::path(market, paid);
    let at = path.iter().position(|on| *on == step).unwrap_or_default() + 1;
    format!("Passo {at} de {} · {}", path.len(), step.name())
}

#[cfg(test)]
mod tests {
    use chrono::{NaiveDate, TimeZone, Utc};
    use mascate_affiliate::{AffiliatePlatform, ProgramRef, PromotionRules};
    use mascate_kernel::{Currency, Money, Timestamp};
    use mascate_marketing::{OfferFacts, PostDraft, SpendOrigin};
    use rust_decimal::Decimal;

    use super::*;

    #[test]
    fn the_step_is_the_first_one_with_nothing_done() {
        use Step::*;
        // linked, posted, paid, spent, sold → step
        let table = [
            ((false, false, false, false, false), Link),
            ((false, true, false, false, true), Link),
            ((true, false, false, false, false), Promote),
            ((true, true, false, false, false), Result),
            ((true, false, false, false, true), Result),
            ((true, true, false, false, true), Result),
            ((true, false, true, false, false), Promote),
            ((true, true, true, false, false), Spend),
            ((true, false, true, false, true), Spend),
            ((true, true, true, false, true), Spend),
            ((true, false, true, true, false), Result),
            ((true, true, true, true, false), Result),
            ((true, false, true, true, true), Result),
            ((true, true, true, true, true), Result),
        ];
        for ((linked, posted, paid, spent, sold), step) in table {
            let progress = Progress {
                awaiting_affiliation: false,
                linked,
                posted,
                paid,
                spent,
                sold,
            };
            assert_eq!(progress.step(), step, "{progress:?}");
        }
    }

    #[test]
    fn an_organic_channel_skips_the_spend_step() {
        use Step::*;
        assert_eq!(Step::path(false, false), [Product, Link, Promote, Result]);
        assert_eq!(
            Step::path(false, true),
            [Product, Link, Promote, Spend, Result]
        );
        assert_eq!(step_text(Result, false, false), "Passo 4 de 4 · Resultado");
        assert_eq!(step_text(Spend, false, true), "Passo 4 de 5 · Gasto");
        let posted = Progress {
            linked: true,
            posted: true,
            ..Progress::default()
        };
        assert_eq!(posted.step(), Result);
    }

    #[test]
    fn an_affiliate_market_puts_the_affiliation_before_the_link() {
        use Step::*;
        assert_eq!(
            Step::path(true, true),
            [Product, Affiliation, Link, Promote, Spend, Result]
        );
        assert_eq!(
            step_text(Affiliation, true, false),
            "Passo 2 de 5 · Afiliação"
        );
        let waiting = Progress {
            awaiting_affiliation: true,
            ..Progress::default()
        };
        assert_eq!(waiting.step(), Affiliation);
        let linked = Progress {
            linked: true,
            ..waiting
        };
        assert_eq!(linked.step(), Promote, "a link never goes back");
    }

    fn at(day: u32) -> Timestamp {
        Utc.with_ymd_and_hms(2026, 10, day, 15, 0, 0).unwrap()
    }

    fn id(n: u128) -> RecordId {
        RecordId::from_u128(n)
    }

    fn program(n: u128, product: Option<&str>) -> Program {
        Program {
            id: id(n),
            platform: AffiliatePlatform::Hotmart,
            name: format!("Programa {n}"),
            rules: PromotionRules::defaults(AffiliatePlatform::Hotmart),
            provisional: product.is_some(),
            product: product.map(str::to_owned),
        }
    }

    fn channel(n: u128, kind: ChannelKind) -> PromotionChannel {
        PromotionChannel {
            id: id(n),
            name: format!("Canal {n}"),
            kind,
            default_tag: format!("canal{n}"),
            keywords: Vec::new(),
            telegram_chat: None,
            posting_times: Vec::new(),
            pinterest_board: None,
        }
    }

    fn link(n: u128, program: &Program, product: &str, channel: u128, day: u32) -> AffiliateLink {
        AffiliateLink {
            id: id(n),
            program: ProgramRef {
                id: program.id,
                platform: program.platform,
                name: program.name.clone(),
            },
            product: product.into(),
            channel: id(channel),
            tag: format!("canal{channel}"),
            pasted: "https://go.hotmart.com/X1".into(),
            tagged: format!("https://go.hotmart.com/X1?src=canal{channel}"),
            short: None,
            created_at: at(day),
        }
    }

    fn post(link: &AffiliateLink, status: PostStatus, copied: bool) -> OfferPost {
        OfferPost {
            id: id(900),
            draft: PostDraft {
                channel: link.channel,
                facts: OfferFacts {
                    link_id: link.id,
                    link: link.tagged.clone(),
                    product: link.product.clone(),
                    platform: "Hotmart".into(),
                    price: None,
                    image: None,
                    price_needs_time: false,
                    forbidden_contacts: Vec::new(),
                },
                text: "Curso".into(),
            },
            status,
            copied_at: copied.then(|| at(12)),
            scheduled_at: None,
            sent: None,
            failure: None,
            created_at: at(12),
            updated_at: at(12),
        }
    }

    fn spend(channel: u128, last_day: u32) -> PromotionSpend {
        PromotionSpend {
            id: id(800),
            channel: id(channel),
            first_day: NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
            last_day: NaiveDate::from_ymd_opt(2026, 10, last_day).unwrap(),
            amount: Money::new(Decimal::from(50), Currency::Brl),
            origin: SpendOrigin::Typed,
            campaign: None,
        }
    }

    fn commission(
        program: &Program,
        product: &str,
        link: Option<RecordId>,
        day: u32,
    ) -> Commission {
        Commission {
            id: id(700),
            platform: program.platform,
            program: program.id,
            program_name: program.name.clone(),
            product: product.into(),
            sold_at: at(day),
            amount: Money::new(Decimal::from(30), Currency::Brl),
            status: CommissionStatus::Approved,
            platform_status: String::new(),
            status_since: at(day),
            tracking: None,
            manual: false,
            payout: None,
            linked_product: None,
            channel: None,
            link,
        }
    }

    #[test]
    fn a_program_added_before_its_link_waits_for_the_link() {
        let added = program(1, Some(" Curso de Fotografia "));
        let held = Held {
            programs: vec![added.clone(), program(2, None)],
            ..Held::default()
        };

        let products = underway(&held);

        assert_eq!(
            products.len(),
            1,
            "a Program without product or link is not listed"
        );
        assert_eq!(products[0].product, "Curso de Fotografia");
        assert_eq!(products[0].progress, Progress::default());
        assert_eq!(products[0].progress.step(), Step::Link);
    }

    #[test]
    fn a_program_whose_producer_has_not_approved_waits_for_the_affiliation() {
        let added = program(1, Some("Curso de Fotografia"));
        let mut held = Held {
            programs: vec![added.clone()],
            affiliations: vec![ProgramAffiliation {
                program: added.id,
                takes: None,
                affiliation_page: None,
                product_page: None,
                request: None,
                earlier: Vec::new(),
                follow_up: false,
                awaited: true,
            }],
            ..Held::default()
        };
        assert_eq!(underway(&held)[0].progress.step(), Step::Affiliation);

        held.affiliations[0].awaited = false;
        assert_eq!(underway(&held)[0].progress.step(), Step::Link);
    }

    #[test]
    fn each_product_of_a_program_goes_its_own_way() {
        let hotmart = program(1, Some("Curso A"));
        let organic = channel(10, ChannelKind::TelegramChannel);
        let meta = channel(11, ChannelKind::PaidSocial);
        let a_on_telegram = link(20, &hotmart, "Curso A", 10, 10);
        let b_on_meta = link(21, &hotmart, "Curso B", 11, 10);
        let mut held = Held {
            programs: vec![hotmart.clone()],
            links: vec![a_on_telegram.clone(), b_on_meta.clone()],
            channels: vec![organic, meta],
            ..Held::default()
        };
        let steps = |held: &Held| -> Vec<(String, Step)> {
            underway(held)
                .into_iter()
                .map(|underway| (underway.product, underway.progress.step()))
                .collect()
        };
        assert_eq!(
            steps(&held),
            [
                ("Curso A".into(), Step::Promote),
                ("Curso B".into(), Step::Promote)
            ]
        );

        // A draft is not divulged; a copied one is.
        held.posts = vec![post(&a_on_telegram, PostStatus::Draft, false)];
        assert_eq!(steps(&held)[0].1, Step::Promote);
        held.posts = vec![post(&a_on_telegram, PostStatus::Draft, true)];
        assert_eq!(steps(&held)[0].1, Step::Result);
        held.posts = vec![post(&a_on_telegram, PostStatus::Scheduled, false)];
        assert_eq!(steps(&held)[0].1, Step::Result);
        held.posts = vec![post(&a_on_telegram, PostStatus::Failed, false)];
        assert_eq!(steps(&held)[0].1, Step::Promote);

        // A sale through the paid link waits for its spend; a spend from
        // before the link was created is another product's.
        held.commissions = vec![commission(&hotmart, "Curso B", Some(b_on_meta.id), 11)];
        assert_eq!(steps(&held)[1].1, Step::Spend);
        held.spends = vec![spend(11, 9)];
        assert_eq!(steps(&held)[1].1, Step::Spend);
        held.spends = vec![spend(11, 10)];
        assert_eq!(steps(&held)[1].1, Step::Result);
    }

    #[test]
    fn a_sale_counts_only_once_the_link_exists_and_never_cancelled() {
        let hotmart = program(1, None);
        let telegram = channel(10, ChannelKind::TelegramChannel);
        let on_telegram = link(20, &hotmart, "Curso A", 10, 10);
        let mut held = Held {
            programs: vec![hotmart.clone()],
            links: vec![on_telegram],
            channels: vec![telegram],
            ..Held::default()
        };
        let step = |held: &Held| underway(held)[0].progress.step();

        held.commissions = vec![commission(&hotmart, "Curso A", None, 9)];
        assert_eq!(step(&held), Step::Promote, "sold before the link");
        let mut cancelled = commission(&hotmart, "Curso A", None, 11);
        cancelled.status = CommissionStatus::Cancelled;
        held.commissions = vec![cancelled];
        assert_eq!(step(&held), Step::Promote);
        // Matched by Program and product, as a sale without the marking.
        held.commissions = vec![commission(&hotmart, "Curso A", None, 11)];
        assert_eq!(step(&held), Step::Result);
    }
}
