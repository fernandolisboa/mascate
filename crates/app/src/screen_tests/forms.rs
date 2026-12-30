//! The forms that open on a click, drawn open: a text cut in one fails here
//! too. The sample is given what only a connected channel brings, as a
//! campaign with its days and a draft with its category's attributes.

use chrono::NaiveDate;
use futures::executor::block_on;
use mascate_commerce::{
    CatalogProduct, CategoryAttribute, CategoryPrediction, ChannelCategory, ChannelIssue,
    ChannelOffer, ChannelPromotion, ChannelPromotions, CouponDiscount, CouponTerms, DraftStart,
    ListingPublisher, ListingToPublish, OfferToJoin, OnSalesChannel, PromotionKind, PromotionPlan,
    PromotionStatus, PublishedListing, Requirement,
};
use mascate_kernel::{Currency, Percentage, PlatformError, SalesChannelKind};
use mascate_marketing::{
    ChannelReputation, ListingReviews, MetricReading, ReputationColor, ReputationSource,
};

use super::*;
use crate::testing::brl;
use crate::{catalog, listings, promotions, reputation};

/// Mercado Livre of a seller in the green, with a campaign, a coupon and a
/// category that asks for long names.
struct Channel;

const DAYS: (NaiveDate, NaiveDate) = (
    NaiveDate::from_ymd_opt(2026, 11, 20).unwrap(),
    NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
);

impl OnSalesChannel for Channel {
    fn sales_channel(&self) -> SalesChannelKind {
        SalesChannelKind::MercadoLivre
    }
}

impl ReputationSource for Channel {
    fn reputation(&self) -> Result<ChannelReputation, PlatformError> {
        let reading = MetricReading {
            rate: Percentage::parse("1,5").unwrap(),
            count: 12,
        };
        Ok(ChannelReputation {
            color: Some(ReputationColor::Green),
            real_color: None,
            protected_until: None,
            period_days: Some(60),
            sales: 1234,
            transactions: 5678,
            claims: reading,
            cancellations: reading,
            delayed_handling: reading,
        })
    }

    fn reviews(&self, _: &str) -> Result<ListingReviews, PlatformError> {
        Ok(ListingReviews {
            stars: [0; 5],
            low: Vec::new(),
        })
    }
}

impl ChannelPromotions for Channel {
    fn promotions(&self) -> Result<Vec<ChannelPromotion>, PlatformError> {
        let promotion = |id: &str, kind, name: &str, coupon| ChannelPromotion {
            id: id.into(),
            kind,
            name: name.into(),
            starts: DAYS.0,
            ends: DAYS.1,
            status: PromotionStatus::Started,
            coupon,
        };
        Ok(vec![
            promotion(
                "C1",
                PromotionKind::SellerCampaign,
                "Semana da Black Friday",
                None,
            ),
            promotion(
                "C2",
                PromotionKind::Coupon,
                "Cupom de fim de ano",
                Some(CouponTerms {
                    discount: CouponDiscount::Percent(Percentage::parse("10").unwrap()),
                    minimum_purchase: brl(100),
                    maximum_discount: Some(brl(30)),
                    budget: brl(1500),
                }),
            ),
        ])
    }

    fn offers(&self, listing: &str) -> Result<Vec<ChannelOffer>, PlatformError> {
        Ok(vec![ChannelOffer {
            listing: listing.into(),
            kind: PromotionKind::SellerCampaign,
            promotion: Some("C1".into()),
            name: "Semana da Black Friday".into(),
            status: PromotionStatus::Started,
            price: Some(brl(1055)),
            starts: Some(DAYS.0),
            ends: Some(DAYS.1),
        }])
    }

    fn create(&self, _: &PromotionPlan) -> Result<ChannelPromotion, PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn change(&self, _: &str, _: &PromotionPlan) -> Result<(), PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn end(&self, _: &str, _: PromotionKind) -> Result<(), PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn join(&self, _: &str, _: &OfferToJoin) -> Result<(), PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn leave(&self, _: &str, _: PromotionKind, _: Option<&str>) -> Result<(), PlatformError> {
        Err(PlatformError::NotFound)
    }
}

impl ListingPublisher for Channel {
    fn currency(&self) -> Currency {
        Currency::Brl
    }

    fn predict_categories(&self, _: &str) -> Result<Vec<CategoryPrediction>, PlatformError> {
        Ok(vec![CategoryPrediction {
            category: ChannelCategory {
                id: "MLB1".into(),
                name: "Fones de ouvido".into(),
            },
            attributes: Vec::new(),
        }])
    }

    fn category_attributes(&self, _: &str) -> Result<Vec<CategoryAttribute>, PlatformError> {
        let attribute = |id: &str, name: &str, requirement| CategoryAttribute {
            id: id.into(),
            name: name.into(),
            requirement,
        };
        Ok(vec![
            attribute("BRAND", "Marca", Requirement::Required),
            attribute(
                "GTIN",
                "Código universal de produto",
                Requirement::Recommended,
            ),
            attribute(
                "RESPONSE",
                "Resposta em frequência máxima do microfone",
                Requirement::Required,
            ),
            attribute("COLOR", "Cor", Requirement::Optional),
        ])
    }

    fn upload_picture(&self, _: &str, _: &[u8]) -> Result<String, PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn validate(&self, _: &ListingToPublish) -> Result<Vec<ChannelIssue>, PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn publish(&self, _: &ListingToPublish) -> Result<PublishedListing, PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn describe(&self, _: &str, _: &str) -> Result<(), PlatformError> {
        Err(PlatformError::NotFound)
    }

    fn find_by_seller_sku(&self, _: &str) -> Result<Vec<PublishedListing>, PlatformError> {
        Ok(Vec::new())
    }
}

impl Running {
    /// Has the modules read [`Channel`], as a Sync does.
    fn read_channel(&mut self) {
        self.app.update(|cx| {
            let listings = listings::listings(cx).unwrap();
            let catalog = catalog::catalog(cx).unwrap();
            let promotions = promotions::promotions(cx).unwrap();
            let reputation = reputation::reputation(cx).unwrap();
            block_on(async {
                reputation.sync(&Channel, &[]).await.unwrap();
                promotions.sync(&Channel).await.unwrap();
                let product = catalog.products().await.unwrap().remove(0);
                let start = DraftStart {
                    available_quantity: 3,
                    pictures: Vec::new(),
                };
                let product = CatalogProduct {
                    id: product.id,
                    sku: product.sku.to_string(),
                    name: product.name,
                };
                listings
                    .create_draft(&product, start, &Channel)
                    .await
                    .unwrap();
            });
        });
    }
}

/// A form: its screen, the clicks that open it, each on the nth text from
/// the top with the words, and a text it shows once open.
type OpenForm = (Destination, &'static [(&'static str, usize)], &'static str);

fn every_form() -> Vec<OpenForm> {
    use Destination::{Affiliate, Place as At, Promotion};
    vec![
        (
            Affiliate(AffiliateTab::Links),
            &[("Criar link", 1)],
            "Como a plataforma chama o produto",
        ),
        (
            Affiliate(AffiliateTab::Programs),
            &[("Regras de divulgação", 0)],
            "Salvar regras",
        ),
        (
            Affiliate(AffiliateTab::Payouts),
            &[("Registrar repasse", 0)],
            "Propor comissões",
        ),
        (
            Promotion(PromotionTab::Channels),
            &[("Modelo do post", 0)],
            "Salvar modelo",
        ),
        (
            Promotion(PromotionTab::Channels),
            &[("Horários", 0)],
            "Salvar horários",
        ),
        (At(Place::Questions), &[("Mudar prazo", 0)], "Prazo"),
        (At(Place::Sales), &[("Nova campanha", 0)], "Conferir"),
        (At(Place::Sales), &[("2× Produto de exemplo", 0)], "Receita"),
        (
            At(Place::Orders),
            &[("2× Produto de exemplo", 0)],
            "Receita R$ 118,00",
        ),
        (At(Place::Products), &[("EXEMPLO-001", 0)], "Renomear SKU"),
        (
            At(Place::Opportunities),
            &[("Editar premissas", 0)],
            "Tarifa estimada",
        ),
        (
            At(Place::Opportunities),
            &[("Nova categoria", 0)],
            "Salvar categoria",
        ),
        (At(Place::Offers), &[("Nova oferta", 0)], "Fornecedor novo:"),
        (
            At(Place::Purchases),
            &[("Nova ordem de compra", 0)],
            "Adicionar item",
        ),
        (
            At(Place::Promotions),
            &[("Desconto", 0)],
            "Preço na promoção",
        ),
        (At(Place::Promotions), &[("Campanha", 0)], "Primeiro dia"),
        (At(Place::Promotions), &[("Cupom", 0)], "Orçamento (R$)"),
        (At(Place::Promotions), &[("Editar", 0)], "Primeiro dia"),
        (
            At(Place::Promotions),
            &[("Adicionar anúncio", 1)],
            "Preço na promoção",
        ),
        (
            At(Place::Listings),
            &[("Editar", 0)],
            "Atributos da categoria",
        ),
        (At(Place::Questions), &[("Novo modelo", 0)], "Salvar modelo"),
        (
            At(Place::Prospects),
            &[("Cadastrar à mão", 0)],
            "Salvar e pontuar",
        ),
        (
            Affiliate(AffiliateTab::Commissions),
            &[("Lançar comissão", 0)],
            "Status",
        ),
        (
            Promotion(PromotionTab::Channels),
            &[("Novo canal", 0)],
            "Nome",
        ),
        (
            Promotion(PromotionTab::Calendar),
            &[("Nova data", 0)],
            "Nome",
        ),
        (
            Promotion(PromotionTab::Spends),
            &[("Lançar gasto", 0)],
            "Valor",
        ),
        (
            Promotion(PromotionTab::Posts),
            &[("Novo post", 0)],
            "Criar post",
        ),
    ]
}

/// Opens every form in both layouts, in a window of `width` with the text
/// at `text_size`, and fails with every text cut or over another one.
#[track_caller]
fn check_every_form(width: Pixels, text_size: TextSize) {
    let mut wrong = Vec::new();
    for layout in [LayoutId::Workspace, LayoutId::Studio] {
        for (screen, clicks, shows) in every_form() {
            let mut app = Running::open(layout, text_size, size(width, TALL));
            app.read_channel();
            let mut painted = app.show(&screen);
            for (text, nth) in clicks {
                painted = app.click(text, *nth);
            }
            wrong.extend(
                wrong_in(&painted, shows, true)
                    .into_iter()
                    .map(|what| format!("{layout:?}, {screen:?} {clicks:?}: {what}")),
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_open_form_fits_the_window_of_the_first_run() {
    check_every_form(window_size::FIRST.width, TextSize::Standard);
}

#[test]
fn every_open_form_fits_the_biggest_text_in_the_smallest_window() {
    check_every_form(window_size::LEAST.width, TextSize::Larger);
}

/// A text cut with "…" looks whole to the checks above.
#[test]
fn what_the_channel_says_shows_to_its_end() {
    let window = size(window_size::FIRST.width, TALL);
    let mut app = Running::open(LayoutId::Workspace, TextSize::Standard, window);
    app.read_channel();

    let promotions = app.show(&Destination::Place(Place::Promotions)).lines();
    app.show(&Destination::Place(Place::Listings));
    let draft = app.click("Editar", 0).lines();

    let says = |lines: &[String], text: &str| lines.iter().any(|line| line.contains(text));
    assert!(says(&promotions, "até 30/11/2026"), "{promotions:#?}");
    assert!(says(&draft, "microfone"), "{draft:#?}");
}

/// Names as long as a Platform's titles, in the list of a picker and in the
/// closed picker after it is chosen.
#[test]
fn a_long_product_name_shows_to_its_end_in_a_picker() {
    let name = "Garrafa térmica de aço inoxidável com parede dupla a vácuo, tampa rosqueável, \
                alça de silicone e infusor removível, 1 litro, zabumba";
    for (text_size, width) in [
        (TextSize::Standard, window_size::FIRST.width),
        (TextSize::Larger, window_size::LEAST.width),
    ] {
        let mut app = Running::open(LayoutId::Workspace, text_size, size(width, TALL));
        app.app.update(|cx| {
            let catalog = catalog::catalog(cx).unwrap();
            block_on(catalog.add_product(name, "LONGO-001")).unwrap();
        });

        app.show(&Destination::Place(Place::Purchases));
        app.click("Nova ordem de compra", 0);
        let list = app.click("Escolha o produto", 0);
        let picked = app.click("LONGO-001", 0);

        for painted in [list, picked] {
            let lines = painted.lines();
            assert!(
                lines.iter().any(|line| line.contains("zabumba")),
                "{text_size:?}: {lines:#?}"
            );
            assert_eq!(painted.cut(), Vec::<String>::new(), "{text_size:?}");
        }
    }
}
