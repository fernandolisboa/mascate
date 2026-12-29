//! Shopee Afiliados as the screens use it (#12, #80, #100): the adapter,
//! where it points, and how its failures read in Portuguese.

use std::sync::Arc;

use gpui_kit::{App, Global};
use mascate_integrations::{ConnectionState, ShopeeAffiliates};
use mascate_kernel::PlatformError;
use mascate_platform::{Build, Environment};

use crate::failures;

/// The Shopee Affiliate Open API's adapter.
pub struct AppShopee(pub Arc<ShopeeAffiliates>);

impl Global for AppShopee {}

pub fn adapter(cx: &App) -> Option<Arc<ShopeeAffiliates>> {
    cx.try_global::<AppShopee>().map(|app| app.0.clone())
}

/// Where the app reaches the Open API: Shopee's or, in a development build
/// only, the URL in `MASCATE_SHOPEE_API_URL`, for a local fake server.
pub fn api_url(build: Build, environment: &Environment) -> String {
    crate::mercado_livre::local_fake(build, environment, "MASCATE_SHOPEE_API_URL")
        .unwrap_or_else(|| mascate_integrations::SHOPEE_AFFILIATE_API_URL.to_owned())
}

/// Why the search is off while the Connection is in `state`; `None` once
/// it is connected.
pub fn search_off(state: &ConnectionState) -> Option<&'static str> {
    match state {
        ConnectionState::Connected => None,
        ConnectionState::AwaitingApproval => Some(
            "A busca na Shopee liga quando a Shopee aprovar o seu acesso à Open API de \
             afiliados e você colar o AppID e o Secret em Configurações › Conexões. Enquanto \
             isso, registre as ofertas à mão em Nova oferta.",
        ),
        ConnectionState::Failed { .. } => Some(
            "Não consegui ler as chaves da Shopee no cofre do sistema; a busca fica desligada. \
             O cadastro em Nova oferta continua funcionando.",
        ),
        ConnectionState::NotConfigured | ConnectionState::Expired => Some(
            "Falta o AppID ou o Secret da Shopee em Configurações › Conexões; a busca fica \
             desligada até lá. O cadastro em Nova oferta continua funcionando.",
        ),
    }
}

/// Why a search failed, as the owner reads it.
pub fn failure(error: &PlatformError) -> String {
    match error {
        PlatformError::NotConnected => {
            "Cole o AppID e o Secret da Shopee em Configurações › Conexões para buscar.".into()
        }
        PlatformError::Expired => {
            "A Shopee não aceitou a assinatura: confira o AppID e o Secret em Configurações › \
             Conexões e se o relógio do computador está certo."
                .into()
        }
        PlatformError::RateLimited => {
            "A Shopee pediu para esperar e continuou pedindo depois de três tentativas. Busque \
             de novo daqui a alguns minutos."
                .into()
        }
        PlatformError::Refused(why) => format!(
            "A Shopee recusou a busca: {}. Confira o que a resposta aponta e tente de novo.",
            failures::reason(why)
        ),
        PlatformError::NotFound => "A Shopee não encontrou o que foi pedido.".into(),
        PlatformError::Failed(why) => failures::unreachable("a Shopee", why),
    }
}

/// Why the Payout by `validationId` is off while the Connection is in
/// `state`; `None` once it is connected.
pub fn validated_off(state: &ConnectionState) -> Option<&'static str> {
    match state {
        ConnectionState::Connected => None,
        ConnectionState::AwaitingApproval => Some(
            "Quando a Shopee aprovar o seu acesso à Open API e você colar o AppID e o Secret em \
             Configurações › Conexões, o repasse da Shopee é lido pelo validationId. Até lá, \
             registre-o em Registrar repasse.",
        ),
        ConnectionState::Failed { .. } => Some(
            "Não consegui ler as chaves da Shopee no cofre do sistema; registre o repasse da \
             Shopee em Registrar repasse.",
        ),
        ConnectionState::NotConfigured | ConnectionState::Expired => Some(
            "Falta o AppID ou o Secret da Shopee em Configurações › Conexões para ler o repasse \
             pelo validationId; até lá, registre-o em Registrar repasse.",
        ),
    }
}

/// Why reading a `validationId` failed, as the owner reads it.
pub fn validated_failure(error: &PlatformError) -> String {
    match error {
        PlatformError::NotConnected => {
            "Cole o AppID e o Secret da Shopee em Configurações › Conexões para ler o repasse."
                .into()
        }
        PlatformError::RateLimited => {
            "A Shopee pediu para esperar e continuou pedindo depois de três tentativas. Tente \
             de novo daqui a alguns minutos."
                .into()
        }
        PlatformError::Refused(why) => format!(
            "A Shopee recusou a consulta: {}. Confira o que a resposta aponta e tente de novo.",
            failures::reason(why)
        ),
        PlatformError::NotFound => {
            "A Shopee não encontrou conversões validadas com esse validationId; confira o \
             número no faturamento."
                .into()
        }
        PlatformError::Expired | PlatformError::Failed(_) => failure(error),
    }
}

/// Why Shopee gave no short link, as the owner reads it; no link was kept.
pub fn link_failure(error: &PlatformError) -> String {
    match error {
        PlatformError::NotConnected => {
            "O link da Shopee é o link curto que a Open API de afiliados devolve, e ela liga \
             quando a Shopee aprovar o seu acesso e você colar o AppID e o Secret em \
             Configurações › Conexões. Nenhum link foi criado."
                .into()
        }
        PlatformError::RateLimited => {
            "A Shopee pediu para esperar e continuou pedindo depois de três tentativas. Crie o \
             link de novo daqui a alguns minutos."
                .into()
        }
        PlatformError::Refused(why) => format!(
            "A Shopee recusou o link: {}. Confira se é o link de um produto ou de uma loja \
             da Shopee.",
            failures::reason(why)
        ),
        PlatformError::NotFound => "A Shopee não encontrou esse produto ou loja.".into(),
        PlatformError::Expired | PlatformError::Failed(_) => failure(error),
    }
}
