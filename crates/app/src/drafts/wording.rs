//! How a Listing Draft and what the Sales Channel says of it read to the
//! owner.

use mascate_commerce::{
    Check, ChecklistItem, DraftKind, Listing, ListingDraft, ListingError, MAX_VARIATIONS,
    MIN_PICTURES, PricingError,
};
use mascate_kernel::{Money, SalesChannelKind};
use mascate_marketing::GeneratedCopy;

use super::form::catalog_id;
use crate::failures;
use crate::forms::amount_text;
use crate::listings;
use crate::sales_channels;

pub(super) fn offered_text(draft: &ListingDraft, kind: SalesChannelKind) -> String {
    format!(
        "O rascunho oferece {} (ASIN {}) {}. Confirme a condição, o preço e o estoque e publique.",
        draft.title,
        catalog_id(draft).unwrap_or("—"),
        sales_channels::on(kind)
    )
}

/// "89,90"; empty for no price yet.
/// What the last text written with AI carried, for the owner reviewing it.
pub(super) fn written_text(written: &GeneratedCopy) -> String {
    let limit = format!(
        "Limite do título nesta categoria: {} caracteres.",
        written.rules.max_title_chars
    );
    let trends = if written.trends_in_title.is_empty() {
        if written.trends.is_empty() {
            "O Mercado Livre não informou termos em alta nesta categoria.".to_owned()
        } else {
            "Nenhum termo em alta da categoria descreve este produto no título.".to_owned()
        }
    } else {
        format!(
            "Termos em alta no título: {}.",
            written.trends_in_title.join(", ")
        )
    };
    let cut = if written.title_cut {
        " O título veio longo duas vezes e foi cortado na última palavra que cabe; confira."
    } else {
        ""
    };
    format!("{limit} {trends}{cut}")
}

pub(super) fn price_text(price: Money) -> String {
    if price.amount().is_zero() {
        String::new()
    } else {
        amount_text(price)
    }
}

pub(super) fn published_text(listing: &Listing, kind: SalesChannelKind) -> String {
    match DraftKind::on(kind) {
        DraftKind::OwnPage => format!(
            "Anúncio {} publicado {} e vinculado ao produto; ele já aparece na lista abaixo.",
            listing.listed.id,
            sales_channels::on(kind)
        ),
        DraftKind::CatalogOffer => format!(
            "Oferta {} enviada {} e vinculada ao produto. {} leva alguns minutos para pô-la à \
             venda; o próximo Sync mostra o status dela na lista abaixo.",
            listing.listed.id,
            sales_channels::to(kind),
            sales_channels::opening(kind)
        ),
    }
}

/// What a checklist item asks for, as the owner reads it.
pub(super) fn check_text(check: &Check, kind: SalesChannelKind) -> String {
    match check {
        Check::Title => "Escreva o título.".into(),
        Check::Category => "Escolha a categoria: use Sugerir pelo título.".into(),
        Check::CatalogItem => format!(
            "Busque pelo GTIN o produto {} que o anúncio oferece.",
            sales_channels::of_channel(kind)
        ),
        Check::Price => "Digite o preço.".into(),
        Check::Attribute { name, .. } => format!("Preencha {name}."),
        Check::Pictures { selected } => format!(
            "Marque pelo menos {MIN_PICTURES} fotos; {} marcada{}.",
            selected,
            if *selected == 1 { "" } else { "s" }
        ),
        Check::Description => {
            "Sem descrição: o anúncio sai, mas uma descrição evita perguntas.".into()
        }
        Check::Stock => match DraftKind::on(kind) {
            DraftKind::OwnPage => "Estoque zero: o anúncio nasce pausado.".into(),
            DraftKind::CatalogOffer => "Estoque zero: a oferta nasce fora de venda.".into(),
        },
        Check::VariationTier => {
            "Dê nome ao que muda entre as variações, como Cor ou Tamanho.".into()
        }
        Check::VariationOption { seller_sku } => {
            format!("Escreva a opção da variação {seller_sku}, como Azul.")
        }
        Check::RepeatedOption(option) => {
            format!("Duas variações têm a opção {option}; cada uma precisa da sua.")
        }
        Check::TooManyVariations => format!("Use até {MAX_VARIATIONS} variações por anúncio."),
        Check::Channel(message) => {
            format!("{}: {}", kind.name(), failures::quoted_reason(message))
        }
    }
}

/// Why an action on a draft for `kind` failed, as the owner reads it.
pub(crate) fn failure(kind: SalesChannelKind, error: &ListingError) -> String {
    match error {
        ListingError::Blocked(_) => "Ainda não dá para publicar: veja o checklist.".into(),
        ListingError::Published(_) => {
            "Esse rascunho já foi publicado; mude o anúncio pela lista de anúncios.".into()
        }
        ListingError::UnknownDraft(_) => {
            "Esse rascunho não existe mais; a lista foi atualizada.".into()
        }
        ListingError::Picture { path, reason } => format!(
            "A foto {} não pode ir {} ({}). Desmarque-a ou troque por uma de até 10 MB que abra no computador.",
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            sales_channels::to(kind),
            failures::reason(reason)
        ),
        ListingError::InvalidGtin => "Digite o GTIN só com os números do código de barras: 8, 12, \
             13 ou 14 dígitos, como na embalagem. O último dígito confere os outros; se ele não \
             bate, algum número foi digitado errado."
            .into(),
        ListingError::NotACatalogOffer(_) => {
            "Esse rascunho é um anúncio próprio; a busca pelo GTIN é para ofertas da Amazon.".into()
        }
        ListingError::DescriptionNotSent(_, error) => format!(
            "O anúncio foi publicado, mas a descrição não foi: {} Use Enviar a descrição no \
             rascunho.",
            sales_channels::failure(kind, error)
        ),
        ListingError::VariationsNotSent(_, error) => format!(
            "O anúncio foi publicado fora de venda, mas as variações não foram: {} Use Enviar as \
             variações no rascunho; ele só vai à venda com elas.",
            sales_channels::failure(kind, error)
        ),
        ListingError::NoVariations(channel) => format!(
            "{} não recebe variações pelo app; tire as variações do rascunho.",
            sales_channels::opening(*channel)
        ),
        ListingError::RepeatedVariation(_) => "Cada produto entra uma vez só nas variações.".into(),
        ListingError::VariationsWithoutTheDraftProduct => {
            "As variações precisam incluir o produto do rascunho.".into()
        }
        other => listings::channel_failure(kind, other),
    }
}

/// A publish refused by the checklist, which the editor shows, or any other
/// failure.
pub(super) enum PublishFailure {
    Blocked(Vec<ChecklistItem>),
    Other(String),
}

impl PublishFailure {
    pub(super) fn of(kind: SalesChannelKind, error: ListingError) -> Self {
        match error {
            ListingError::Blocked(checklist) => PublishFailure::Blocked(checklist),
            other => PublishFailure::Other(failure(kind, &other)),
        }
    }
}

/// Why a draft has no suggested price, as the owner reads it.
pub(super) fn price_failure(error: &PricingError, kind: SalesChannelKind) -> String {
    match error {
        PricingError::NoFeeBasis => match DraftKind::on(kind) {
            DraftKind::OwnPage => "Escolha a categoria para o app saber a tarifa.".into(),
            DraftKind::CatalogOffer => format!(
                "Busque o produto {} pelo GTIN para o app saber a tarifa.",
                sales_channels::of_channel(kind)
            ),
        },
        PricingError::NoCost(_) => "O produto não tem custo médio nem oferta de fornecedor; \
             digite o preço."
            .into(),
        PricingError::Unreachable => "Nenhum preço chega à margem alvo: tarifa, imposto e \
             margem alvo somam 100% ou mais."
            .into(),
        PricingError::Unsettled => format!(
            "A tarifa {} mudou a cada preço consultado; digite o preço.",
            sales_channels::of_channel(kind)
        ),
        PricingError::Platform(error) => sales_channels::failure(kind, error),
        PricingError::Listing(error) => failure(kind, error),
        other => format!("Não consegui calcular: {other}"),
    }
}
