//! What a post takes from its Affiliate Link: the offer and its Program, what
//! the Program's rules leave out, and the text the Template makes of them.

use std::path::PathBuf;

use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliateLink, Practice, Program, PromotionRules, RuleWarning,
    ShownPrice, Standing, short_link_flag,
};
use mascate_catalog::Catalog;
use mascate_commerce::is_picture;
use mascate_marketing::{
    ChannelKind, Contact, OfferFacts, OfferPosts, OfferPrice, PostDraft, PostImage,
    PromotionChannel,
};
use mascate_platform::Flag;

use super::wording::post_failure;
use crate::affiliate::failure;
use crate::affiliate_links::promotion;

/// What a post knows of its offer before the price: the link, its
/// Program, and the Product's name and photos when the link's product is
/// linked to one.
#[derive(Clone)]
pub(crate) struct Offer {
    pub link: AffiliateLink,
    pub program: Program,
    pub product: String,
    pub photos: Vec<PathBuf>,
}

/// Reads the offer of `link`.
pub(crate) async fn read_offer(
    affiliate: &Affiliate,
    catalog: Option<&Catalog>,
    link: AffiliateLink,
) -> Result<Offer, AffiliateError> {
    let program = affiliate.program(link.program.id).await?;
    let linked = affiliate.linked_product(program.id, &link.product).await?;
    let mut product = link.product.clone();
    let mut photos = Vec::new();
    if let (Some(id), Some(catalog)) = (linked, catalog) {
        // A Product deleted since it was linked leaves the Platform's name.
        if let Ok(found) = catalog.product(id).await {
            product = found.name;
            photos = catalog
                .files(id)
                .await
                .map(|files| {
                    files
                        .into_iter()
                        .map(|file| file.path)
                        .filter(|path| is_picture(path))
                        .collect()
                })
                .unwrap_or_default();
        }
    }
    Ok(Offer {
        link,
        program,
        product,
        photos,
    })
}

/// The contacts a Program's rules keep out of a post: an e-mail where
/// e-mail promotion is not allowed, a phone where direct messages are not.
pub(crate) fn forbidden_contacts(rules: &PromotionRules) -> Vec<Contact> {
    [
        (Practice::Email, Contact::Email),
        (Practice::DirectMessage, Contact::Phone),
    ]
    .into_iter()
    .filter(|(practice, _)| rules.standing(*practice) != Standing::Allowed)
    .map(|(_, contact)| contact)
    .collect()
}

/// The Short Link a post on `channel` carries in place of the whole link,
/// when the link has one. Pinterest takes only the whole link: it blocks
/// some shorteners and links that redirect (ADR 0035, decision 7).
pub(super) fn short_link_for(link: &AffiliateLink, channel: &PromotionChannel) -> Option<String> {
    link.short
        .clone()
        .filter(|_| channel.kind != ChannelKind::Pinterest)
}

/// A price for a post, and whether the owner typed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GivenPrice {
    pub price: OfferPrice,
    pub typed: bool,
}

/// A drafted post and what its Program said of it.
pub(crate) struct Gathered {
    pub draft: PostDraft,
    /// The Restricted Features the post uses, turned on by the owner.
    pub restricted: Vec<RuleWarning>,
    /// The Restricted Feature that took the price off, when it is off.
    pub refused: Option<Flag>,
}

/// Drafts the post of `offer` for `channel` with `price`, `image` and
/// `pitch`. A price a Restricted Feature that is off refuses, as Amazon's
/// typed one, leaves the post without a price.
pub(crate) async fn gather(
    affiliate: &Affiliate,
    posts: &OfferPosts,
    offer: &Offer,
    channel: &PromotionChannel,
    price: Option<GivenPrice>,
    image: Option<PostImage>,
    pitch: Option<&str>,
) -> Result<Gathered, String> {
    let mut asked = promotion(channel);
    asked.price = price.map(|given| ShownPrice {
        typed: given.typed,
        seen_at: Some(given.price.seen_at),
    });
    let mut short = short_link_for(&offer.link, channel);
    asked.shortened = short.is_some();
    let mut refused = None;
    let warnings = loop {
        match affiliate.ensure_allowed(offer.program.id, &asked).await {
            Ok(warnings) => break warnings,
            // The Short Link's Restricted Feature was turned off after it
            // was made: the post goes with the whole link.
            Err(AffiliateError::Restricted(flag))
                if asked.shortened && short_link_flag(offer.program.platform) == Some(flag) =>
            {
                short = None;
                asked.shortened = false;
            }
            Err(AffiliateError::Restricted(flag)) if asked.price.is_some() => {
                asked.price = None;
                refused = Some(flag);
            }
            Err(error) => return Err(failure(&error)),
        }
    };
    let price = price.filter(|_| refused.is_none());
    let facts = OfferFacts {
        link_id: offer.link.id,
        link: short.unwrap_or_else(|| offer.link.tagged.clone()),
        product: offer.product.clone(),
        platform: offer.program.platform.name().to_owned(),
        price: price.map(|given| given.price),
        image,
        price_needs_time: offer.program.rules.price_needs_time,
        forbidden_contacts: forbidden_contacts(&offer.program.rules),
    };
    let draft = posts
        .pitched_draft(&facts, channel, pitch)
        .await
        .map_err(|error| post_failure(&error))?;
    Ok(Gathered {
        draft,
        restricted: warnings
            .into_iter()
            .filter(|warning| matches!(warning, RuleWarning::Restricted(_)))
            .collect(),
        refused,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::Utc;
    use mascate_affiliate::{
        AMAZON_SHORT_LINK, AMAZON_TYPED_PRICE, AffiliatePlatform, CommissionStatus, LinkShortener,
        LinkTagger, ManualCommission, NewAffiliateLink, Promotion, Shortened, TagRefusal,
    };
    use mascate_kernel::{Currency, Money, PlatformError, SystemClock, Timestamp, UuidV7Generator};
    use mascate_marketing::{
        ChannelKind, NewPromotionChannel, PRICE_NOTICE, PromotionChannels, price_time,
    };
    use mascate_platform::{Database, Flags, Registry, migrate};

    use super::*;
    use crate::startup::MODULE_MIGRATIONS;

    struct Tagger(AffiliatePlatform);

    impl LinkTagger for Tagger {
        fn platform(&self) -> AffiliatePlatform {
            self.0
        }

        fn tag(&self, link: &str, tag: &str) -> Result<String, TagRefusal> {
            Ok(format!("{link}?tag={tag}"))
        }
    }

    struct Shortener;

    impl LinkShortener for Shortener {
        fn shorten(&self, _: &str, path: &str) -> Result<Shortened, PlatformError> {
            Ok(Shortened {
                url: format!("https://mascate.short.gy/{path}"),
                key: path.to_owned(),
            })
        }

        fn clicks(
            &self,
            _: &str,
            _: std::ops::RangeInclusive<chrono::NaiveDate>,
        ) -> Result<Vec<mascate_affiliate::DayClicks>, PlatformError> {
            Ok(Vec::new())
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        flags: Flags,
        affiliate: Affiliate,
        posts: OfferPosts,
        offer: Offer,
        channel: PromotionChannel,
    }

    async fn amazon() -> Fixture {
        promoting(AffiliatePlatform::Amazon, ChannelKind::TelegramChannel).await
    }

    /// A link of a `platform` Program for a channel of `kind`.
    async fn promoting(platform: AffiliatePlatform, kind: ChannelKind) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let database = Arc::new(
            Database::open(&dir.path().join("mascate.db"))
                .await
                .unwrap(),
        );
        let (clock, ids) = (Arc::new(SystemClock), Arc::new(UuidV7Generator));
        migrate(&database, clock.as_ref(), MODULE_MIGRATIONS)
            .await
            .unwrap();
        let affiliate = Affiliate::new(database.clone(), clock.clone(), ids.clone());
        let commission = affiliate
            .record_manual(ManualCommission {
                platform,
                program: String::new(),
                product: "Kindle".into(),
                sold_at: Utc::now(),
                amount: Money::new(5.into(), Currency::Brl),
                status: CommissionStatus::Pending,
            })
            .await
            .unwrap();
        let channel = PromotionChannels::new(database.clone(), clock.clone(), ids.clone())
            .create(&NewPromotionChannel {
                name: "Ofertas".into(),
                kind,
                default_tag: "ofertas".into(),
                keywords: Vec::new(),
                telegram_chat: None,
            })
            .await
            .unwrap();
        let link = affiliate
            .create_link(
                &NewAffiliateLink {
                    program: commission.program,
                    product: "Kindle".into(),
                    pasted: "https://www.amazon.com.br/dp/B0ABCDEFGH".into(),
                    channel: channel.id,
                    tag: "mascate-tg-20".into(),
                    promotion: Promotion::default(),
                },
                &Tagger(platform),
            )
            .await
            .unwrap()
            .link;
        let offer = read_offer(&affiliate, None, link).await.unwrap();
        Fixture {
            _dir: dir,
            flags: Flags::new(
                database.clone(),
                Registry::new(&[mascate_affiliate::FLAGS]).unwrap(),
                clock.clone(),
                ids.clone(),
            ),
            posts: OfferPosts::new(database, clock, ids),
            affiliate,
            offer,
            channel,
        }
    }

    fn typed(seen_at: Timestamp) -> GivenPrice {
        GivenPrice {
            price: OfferPrice {
                price: Money::new(rust_decimal::Decimal::new(14990, 2), Currency::Brl),
                before: None,
                seen_at,
            },
            typed: true,
        }
    }

    #[test]
    fn an_amazon_post_has_no_price_until_its_restricted_feature_is_on() {
        futures::executor::block_on(async {
            let f = amazon().await;
            let seen_at = Utc::now();
            let off = gather(
                &f.affiliate,
                &f.posts,
                &f.offer,
                &f.channel,
                Some(typed(seen_at)),
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(off.refused, Some(AMAZON_TYPED_PRICE));
            assert_eq!(off.draft.facts.price, None);
            assert!(!off.draft.text.contains("R$"), "{}", off.draft.text);
            assert!(off.draft.text.contains("?tag=mascate-tg-20"));
            // Amazon forbids e-mail and direct messages by default.
            assert_eq!(
                off.draft.facts.forbidden_contacts,
                vec![Contact::Email, Contact::Phone]
            );

            f.flags
                .turn_on(
                    f.flags
                        .request_turn_on(AMAZON_TYPED_PRICE.key)
                        .unwrap()
                        .confirm("teste"),
                )
                .await
                .unwrap();
            let on = gather(
                &f.affiliate,
                &f.posts,
                &f.offer,
                &f.channel,
                Some(typed(seen_at)),
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(on.refused, None);
            assert_eq!(
                on.restricted,
                vec![RuleWarning::Restricted(AMAZON_TYPED_PRICE)]
            );
            assert!(on.draft.text.contains("R$ 149,90"));
            assert!(on.draft.text.contains(&price_time(seen_at)));
            assert!(on.draft.text.contains(PRICE_NOTICE));
        });
    }

    impl Fixture {
        /// Gives the link its Short Link and reads the offer again.
        async fn shortened(mut self) -> Self {
            let link = self
                .affiliate
                .shorten(self.offer.link.id, &Shortener)
                .await
                .unwrap()
                .link;
            self.offer = read_offer(&self.affiliate, None, link).await.unwrap();
            self
        }

        async fn text(&self) -> String {
            gather(
                &self.affiliate,
                &self.posts,
                &self.offer,
                &self.channel,
                None,
                None,
                None,
            )
            .await
            .unwrap()
            .draft
            .text
        }
    }

    #[test]
    fn a_telegram_post_carries_the_short_link_and_a_pinterest_one_the_whole_link() {
        futures::executor::block_on(async {
            let telegram = promoting(AffiliatePlatform::Hotmart, ChannelKind::TelegramChannel)
                .await
                .shortened()
                .await;
            let short = telegram.offer.link.short.clone().unwrap();
            let posted = gather(
                &telegram.affiliate,
                &telegram.posts,
                &telegram.offer,
                &telegram.channel,
                None,
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(posted.draft.facts.link, short);
            assert!(posted.draft.text.contains(&short), "{}", posted.draft.text);
            assert!(
                !posted.draft.text.contains("?tag="),
                "{}",
                posted.draft.text
            );

            let pinterest = promoting(AffiliatePlatform::Hotmart, ChannelKind::Pinterest)
                .await
                .shortened()
                .await;
            let tagged = pinterest.offer.link.tagged.clone();
            let text = pinterest.text().await;
            assert!(text.contains(&tagged), "{text}");
            assert!(!text.contains("short.gy"), "{text}");
        });
    }

    #[test]
    fn a_short_link_whose_flag_was_turned_off_gives_way_to_the_whole_link() {
        futures::executor::block_on(async {
            let f = amazon().await;
            f.flags
                .turn_on(
                    f.flags
                        .request_turn_on(AMAZON_SHORT_LINK.key)
                        .unwrap()
                        .confirm("teste"),
                )
                .await
                .unwrap();
            let f = f.shortened().await;
            assert!(f.text().await.contains("short.gy"));

            f.flags
                .turn_off(AMAZON_SHORT_LINK.key, "teste")
                .await
                .unwrap();
            let text = f.text().await;

            assert!(text.contains("?tag=mascate-tg-20"), "{text}");
            assert!(!text.contains("short.gy"), "{text}");
        });
    }
}
