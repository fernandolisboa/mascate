//! The stock of the listings on every connected Sales Channel follows its
//! Stock Share of the app's (#18, #125, ADR 0033): after every stock
//! movement the app reads each channel's Orders and then sends what
//! changed, off the UI thread. What cannot go now waits in the queue on
//! Anúncios, and the next Sync sends it.

use std::sync::Arc;

use gpui_kit::{App, Global};
use mascate_commerce::{ListingError, MirroredStock, SalesChannel, StockMirror, StockSend};
use mascate_kernel::{PlatformError, SalesChannelKind};

use crate::background::{Failure, Party};
use crate::failures;
use crate::forms::count;
use crate::orders;
use crate::sales_channels::{self, ChannelPorts};

/// The app's Stock Mirror; absent when the database did not open.
pub struct AppStockMirror(pub Arc<StockMirror>);

impl Global for AppStockMirror {}

pub fn mirror(cx: &App) -> Option<Arc<StockMirror>> {
    cx.try_global::<AppStockMirror>().map(|app| app.0.clone())
}

/// Sends the stock still to send to `channels` in one go, so the shares
/// that go down on one channel reach it before the ones that go up on
/// another, and says why some of it did not get there.
pub async fn send(
    mirror: &StockMirror,
    channels: &[ChannelPorts],
) -> (StockSend, Vec<(Party, Failure)>) {
    let listings: Vec<&dyn SalesChannel> = channels
        .iter()
        .map(|channel| channel.listings.as_ref())
        .collect();
    let sent = match mirror.send(&listings).await {
        Ok(sent) if sent.failed == 0 => return (sent, Vec::new()),
        Ok(sent) => sent,
        Err(error) => return (StockSend::default(), vec![own_failure(&error)]),
    };
    let failed = match mirror.mirrored().await {
        Ok(mirrored) => channels
            .iter()
            .filter_map(|channel| not_sent(channel.kind(), &mirrored))
            .collect(),
        Err(error) => vec![own_failure(&error)],
    };
    (sent, failed)
}

fn own_failure(error: &ListingError) -> (Party, Failure) {
    let what = "Não consegui enviar o estoque aos anúncios";
    (Party::App, failures::technical(what, error).into())
}

/// The listings of `kind` whose stock last failed to get there, and why.
fn not_sent(kind: SalesChannelKind, mirrored: &[MirroredStock]) -> Option<(Party, Failure)> {
    let failed: Vec<&PlatformError> = mirrored
        .iter()
        .filter(|stock| stock.channel == kind)
        .filter_map(|stock| Some(&stock.last_failure.as_ref()?.error))
        .collect();
    let error = failed
        .iter()
        .find(|error| ***error == PlatformError::Expired)
        .or(failed.first())?;
    let why = sales_channels::failure(kind, error);
    Some((
        kind.into(),
        match error {
            // The same words as the other jobs a refused login stops.
            PlatformError::Expired => Failure::of(error, why),
            _ => format!(
                "{} {} com o estoque antigo; o próximo Sync tenta de novo. {why}",
                count(failed.len(), "anúncio está", "anúncios estão"),
                sales_channels::on(kind)
            )
            .into(),
        },
    ))
}

/// Sends the stock still to send to each connected channel, right after
/// an Order Sync of each (`orders::round`), and tells the owner what that
/// Sync brought. Each Listing keeps how its send went, so nothing here
/// waits for the answer.
pub fn send_after_movement(cx: &mut App) {
    let Some(round) = orders::sync_now(cx) else {
        return;
    };
    cx.spawn(async move |cx| {
        let outcome = round.await;
        cx.update(|cx| orders::finished(&outcome, cx));
    })
    .detach();
}
