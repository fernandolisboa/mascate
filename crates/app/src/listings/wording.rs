//! How Listings, their stock and what went wrong with them read to the owner.

use gpui_kit::Hsla;
use mascate_commerce::{
    Listing, ListingError, ListingStatus, ListingSync, MAX_AVAILABILITY_DAYS, MirroredStock,
    SentPrice, SentPriceState, StockSend,
};
use mascate_kernel::SalesChannelKind;

use crate::appearance::Tokens;
use crate::catalog;
use crate::drafts;
use crate::failures;
use crate::sales_channels;

pub(super) fn status_name(status: ListingStatus) -> &'static str {
    match status {
        ListingStatus::Active => "Ativo",
        ListingStatus::Paused => "Pausado",
        ListingStatus::OutOfStock => "Sem estoque",
        ListingStatus::Closed => "Encerrado",
        ListingStatus::UnderReview => "Em revisão",
        ListingStatus::Inactive => "Inativo",
    }
}

pub(super) fn status_ink(status: ListingStatus, t: &Tokens) -> Hsla {
    match status {
        ListingStatus::Active => t.success,
        ListingStatus::UnderReview | ListingStatus::Inactive => t.danger,
        ListingStatus::Paused | ListingStatus::OutOfStock | ListingStatus::Closed => t.text2,
    }
}

/// Where a price sent to a channel that applies it later stands.
pub(super) fn sent_price_text(sent: &SentPrice, listing: &Listing) -> String {
    let price = sent.price.to_pt_br();
    let at = catalog::day_and_time(sent.sent_at);
    match sent.state {
        SentPriceState::Waiting => format!(
            "Preço de {price} enviado em {at}; {} ainda aplica, e o próximo Sync confirma.",
            sales_channels::the(listing.channel)
        ),
        SentPriceState::NotApplied => format!(
            "{} não aplicou o preço de {price} enviado em {at}: o anúncio continua a {}. \
             Envie de novo ou confira no painel {}.",
            sales_channels::opening(listing.channel),
            listing.listed.price.to_pt_br(),
            sales_channels::of_channel(listing.channel)
        ),
    }
}

pub(super) fn stock_text(units: u32, channel: SalesChannelKind) -> String {
    let on = sales_channels::on(channel);
    match units {
        0 => format!("sem estoque {on}"),
        units => format!("{units} em estoque {on}"),
    }
}

/// How a listing's stock follows its Stock Share of the app's, in one
/// line.
pub(super) fn stock_line(listing: &Listing, stock: Option<&MirroredStock>) -> String {
    if listing.listed.status == ListingStatus::Paused {
        return "Pausado por você: não recebe parte do estoque do produto, que fica para os \
                outros anúncios dele."
            .into();
    }
    let Some((stock, on_hand, share)) =
        stock.and_then(|stock| Some((stock, stock.on_hand?, stock.share?)))
    else {
        return "O estoque deste anúncio ainda não segue o app: o produto nunca entrou no \
                estoque. Ele passa a seguir no primeiro recebimento em Compras."
            .into();
    };
    let channel = listing.channel;
    let part = format!("Parte deste anúncio: {} de {}", share, units(on_hand));
    match (stock.to_send, stock.last_sent) {
        (Some(_), _) => format!("{part}, na fila para enviar."),
        (None, Some(sent)) => format!(
            "{part}, enviada {} em {}.",
            sales_channels::to(channel),
            catalog::day_and_time(sent.at)
        ),
        (None, None) => format!("{part}, igual {}.", sales_channels::to(channel)),
    }
}

pub(super) fn units(count: u32) -> String {
    match count {
        1 => "1 unidade".into(),
        count => format!("{count} unidades"),
    }
}

/// What a send of stock did, as a sentence to follow another, or nothing.
pub(super) fn stock_sent(sent: &StockSend) -> String {
    let mut text = String::new();
    match sent.sent {
        0 => {}
        1 => text.push_str(" Estoque enviado a 1 anúncio."),
        count => text.push_str(&format!(" Estoque enviado a {count} anúncios.")),
    }
    match sent.failed {
        0 => {}
        1 => text.push_str(" 1 anúncio não recebeu o estoque e ficou na fila."),
        count => text.push_str(&format!(
            " {count} anúncios não receberam o estoque e ficaram na fila."
        )),
    }
    match sent.held {
        0 => {}
        1 => text.push_str(
            " 1 anúncio espera a parte de outro anúncio do produto diminuir antes de subir.",
        ),
        count => text.push_str(&format!(
            " {count} anúncios esperam a parte de outros anúncios do produto diminuir antes de \
             subir."
        )),
    }
    if text.is_empty() {
        text.push_str(" Nenhum estoque a enviar.");
    }
    text
}

/// "ao ML", "à Amazon": where a price goes, short enough for a button.
pub(super) fn send_to(kind: SalesChannelKind) -> String {
    match kind {
        SalesChannelKind::MercadoLivre => "ao ML".into(),
        other => sales_channels::to(other),
    }
}

/// What the Sync did on one channel.
pub(super) fn synced_line(report: &ListingSync) -> String {
    let mut text = format!(
        "{} anúncios lidos, {} novos e {} com mudanças.",
        report.read, report.new, report.changed
    );
    if report.gone > 0 {
        text.push_str(&format!(
            " {} que o canal de venda não tem mais ficaram como encerrados.",
            report.gone
        ));
    }
    text
}

pub(crate) fn failure(error: &ListingError) -> String {
    channel_failure(SalesChannelKind::MercadoLivre, error)
}

/// Why an action on a listing of `kind` failed, as the owner reads it.
pub(crate) fn channel_failure(kind: SalesChannelKind, error: &ListingError) -> String {
    match error {
        ListingError::UnknownListing(_) => {
            "Esse anúncio não existe mais; a lista foi atualizada.".into()
        }
        ListingError::InvalidPrice => "O preço precisa ser maior que zero, em reais.".into(),
        ListingError::Repriced => "A reprecificação automática cuida do preço deste anúncio; \
             desligue-a abaixo para enviar um preço seu."
            .into(),
        ListingError::NotActive => "Só um anúncio ativo pode ser pausado; sincronize para ver o \
             status de agora."
            .into(),
        ListingError::NotPaused => "Só um anúncio pausado pode ser reativado; sincronize para ver \
             o status de agora."
            .into(),
        ListingError::NoStockToSell => "O anúncio está sem estoque no Mercado Livre e \
             continuaria pausado. Dê entrada no estoque em Compras: quando o estoque chega ao \
             anúncio, o Mercado Livre reativa sozinho o que pausou por falta de estoque."
            .into(),
        ListingError::InvalidAvailability => {
            format!("O prazo para ter o produto vai de 1 a {MAX_AVAILABILITY_DAYS} dias.")
        }
        ListingError::NoOrdersAccepted => {
            "O anúncio precisa aceitar pelo menos 1 encomenda ao mesmo tempo.".into()
        }
        ListingError::OtherChannel { listing, channel } => format!(
            "Esse anúncio é {}, não {}; a lista foi atualizada.",
            sales_channels::of_channel(*listing),
            sales_channels::of_channel(*channel)
        ),
        ListingError::NotTheRanking => "A ordem precisa ter cada canal conectado uma vez só; \
             a lista foi atualizada."
            .into(),
        ListingError::Stock(_) => failures::technical("Não consegui ler o estoque", error),
        ListingError::Platform(error) => sales_channels::failure(kind, error),
        ListingError::Unreadable(_) | ListingError::Sql(_) => {
            failures::technical("Não consegui ler ou gravar no banco", error)
        }
        ListingError::UnknownDraft(_)
        | ListingError::Published(_)
        | ListingError::Blocked(_)
        | ListingError::Picture { .. }
        | ListingError::DescriptionNotSent(..)
        | ListingError::InvalidGtin
        | ListingError::NotACatalogOffer(_)
        | ListingError::VariationsNotSent(..)
        | ListingError::NoVariations(_)
        | ListingError::RepeatedVariation(_)
        | ListingError::VariationsWithoutTheDraftProduct => drafts::failure(kind, error),
    }
}
