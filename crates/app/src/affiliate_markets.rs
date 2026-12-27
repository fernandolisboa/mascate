//! Where each affiliate Platform shows its products to affiliates, and what
//! to copy from there into Garimpo while the app does not read it (ADR
//! 0039, decision 6). One source, like the credential guides (ADR 0029):
//! the addresses are checked in the slice and in the regression pass.

use mascate_affiliate::AffiliatePlatform;

/// A Platform's affiliate market.
#[derive(Debug, Clone, Copy)]
pub struct Market {
    pub platform: AffiliatePlatform,
    /// Where the owner logs in; the steps say where the market is from
    /// there, since the market's own address needs the login.
    pub url: &'static str,
    pub steps: &'static [&'static str],
    /// How the owner becomes an affiliate of a product there.
    pub affiliating: &'static str,
    /// Where it shows whether the producer approves each affiliate.
    pub approval: &'static str,
}

/// The Platforms with an affiliate market, in the Work Context's order.
pub const MARKET_PLATFORMS: [AffiliatePlatform; 4] = [
    AffiliatePlatform::Hotmart,
    AffiliatePlatform::Kiwify,
    AffiliatePlatform::Monetizze,
    AffiliatePlatform::Eduzz,
];

const COPY: &str = "Abra um produto e copie o endereço da página, o nome e os números que \
                    aparecerem: preço, comissão, temperatura ou vendas, avaliações e o produtor. \
                    Em Cadastrar à mão, cole e digite; o Mascate pontua na hora.";

/// The market of `platform`; `None` on Platforms without one, where the
/// owner promotes any product of the store.
pub fn market(platform: AffiliatePlatform) -> Option<Market> {
    let (url, steps, affiliating, approval): (_, &'static [&'static str], _, _) = match platform {
        AffiliatePlatform::Hotmart => (
            "https://app.hotmart.com",
            &[
                "Entre na Hotmart com a sua conta e abra Navegue > Mercado de afiliação, ou \
                 Produtos > Afiliar-se a um produto.",
                "Escolha a categoria e ordene pelos mais quentes ou pelos mais recentes. O \
                 filtro Afiliação imediata mostra os que não pedem aprovação do produtor.",
                COPY,
            ],
            "Para se afiliar, use Afilie-se agora ou Solicitar afiliação na página do \
             produto; o pedido fica em Produtos > Meus produtos > Sou Afiliado(a).",
            "Na página do produto, o botão Afilie-se agora é afiliação imediata, e Solicitar \
             afiliação quer dizer que o produtor aprova. No mercado, o filtro Afiliação \
             imediata mostra só os que não pedem aprovação.",
        ),
        AffiliatePlatform::Kiwify => (
            "https://dashboard.kiwify.com.br",
            &[
                "Entre na Kiwify e abra Marketplace no menu principal. Só aparecem produtos \
                 com mais de R$ 5 mil vendidos, na ordem do faturamento recente; filtre por \
                 preço, comissão e categoria.",
                COPY,
            ],
            "Para se afiliar, clique em Solicitar afiliação na página do produto: a \
             aprovação é automática ou manual, como o produtor escolheu. Aprovado, o link \
             fica em Produtos > Minhas afiliações.",
            "O botão é o mesmo nos dois casos: Solicitar afiliação. Se o produto aparecer logo \
             depois em Produtos > Minhas afiliações, a aprovação foi automática; se não, espera \
             o produtor.",
        ),
        AffiliatePlatform::Monetizze => (
            "https://app.monetizze.com.br",
            &[
                "Entre na Monetizze e abra Vitrine de afiliação no menu lateral (Loja, no \
                 painel antigo). O Hall da Fama ordena pelos BARs (vendas, afiliados, \
                 reembolsos e chargebacks), Em Destaque tem os que passaram de R$ 250 mil \
                 vendidos, Oportunidades os de R$ 50 mil a R$ 250 mil e Mais Recentes os que \
                 acabaram de entrar; a Busca avançada filtra por tipo, comissão, categoria e \
                 preço.",
                COPY,
            ],
            "Para se afiliar, clique em Promover este produto na página do produto e aceite \
             os Termos de Afiliação: com afiliação aberta você já vira afiliado; na \
             fechada, o pedido fica em Afiliados > Solicitações Enviadas até o produtor \
             aprovar. Os links ficam em Produtos > Meus produtos > URL's.",
            "Depois de Promover este produto, a afiliação aberta já dá os links em Produtos > \
             Meus produtos; a fechada deixa o pedido em Afiliados > Solicitações Enviadas, \
             esperando o produtor.",
        ),
        AffiliatePlatform::Eduzz => (
            "https://orbita.eduzz.com",
            &[
                "Entre no MyEduzz e abra Vitrine no menu lateral. Mais Vendidos mostra os que \
                 os afiliados mais venderam nos últimos 30 dias e Novidades, os que acabaram de \
                 entrar; use a busca e os Filtros.",
                COPY,
            ],
            "Para se afiliar, clique em Afiliar-se agora na página do produto: com a \
             afiliação automática ativa você já vira afiliado; nos outros, o pedido vai \
             para o produtor aprovar.",
            "Depois de Afiliar-se agora, a afiliação automática já vale na hora; nos outros \
             produtos, o pedido vai para o produtor aprovar.",
        ),
        AffiliatePlatform::Shopee
        | AffiliatePlatform::Amazon
        | AffiliatePlatform::MercadoLivre
        | AffiliatePlatform::Magalu
        | AffiliatePlatform::Other => return None,
    };
    Some(Market {
        platform,
        url,
        steps,
        affiliating,
        approval,
    })
}

/// Where the owner becomes an affiliate on `platform`, with what the link
/// says: the product's own `page` when a Prospect has it, else the market.
pub fn affiliation_link(
    platform: AffiliatePlatform,
    page: Option<&str>,
) -> Option<(String, String)> {
    match page {
        Some(page) => Some(("Abrir página de afiliação".into(), page.to_owned())),
        None => market(platform).map(|market| {
            (
                format!("Abrir o mercado da {} para se afiliar", platform.name()),
                market.url.to_owned(),
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_market_platform_has_a_market_and_no_other_does() {
        for platform in AffiliatePlatform::ALL {
            assert_eq!(
                market(platform).is_some(),
                platform.has_affiliate_market(),
                "{}",
                platform.name()
            );
            assert_eq!(
                market(platform).is_some(),
                MARKET_PLATFORMS.contains(&platform),
                "{}",
                platform.name()
            );
        }
    }

    #[test]
    fn each_market_opens_a_secure_page_and_says_how_to_affiliate() {
        for platform in MARKET_PLATFORMS {
            let market = market(platform).unwrap();
            assert!(market.url.starts_with("https://"), "{}", market.url);
            assert_eq!(
                affiliation_link(platform, None).unwrap().1,
                market.url,
                "without the product's page, the market"
            );
            assert!(market.steps.contains(&COPY), "{}", platform.name());
            for text in [market.affiliating, market.approval] {
                assert!(text.to_lowercase().contains("afilia"), "{text}");
            }
        }
    }
}
