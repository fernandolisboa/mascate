//! Buscar na Shopee (#12), on the Ofertas screen: searches the Shopee
//! Affiliate Open API for items or shops and keeps the chosen items as
//! Supplier Offers. "Criar link" on an item asks Shopee for its short link
//! tagged with a Promotion Channel's marking (#100), with the item's link
//! as found. Off, with the reason, while the Connection waits for Shopee's
//! approval; registering offers by hand keeps working below it.

use chrono::Utc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Entity, EventEmitter, Subscription, Window, div};
use mascate_affiliate::AffiliatePlatform;
use mascate_catalog::{
    CatalogError, FoundOffer, FoundShop, OfferOrder, OfferSearch, OfferSource, ProductSource,
    SearchedOffer,
};
use mascate_integrations::{Connection, ConnectionState};
use mascate_kernel::{RecordId, Timestamp};
use mascate_marketing::{OfferPrice, PromotionChannel};

use crate::affiliate::affiliate;
use crate::affiliate_links::{
    create_on_platform, created_text, link_failure, tagger, warning_text,
};
use crate::appearance::look;
use crate::catalog;
use crate::connections::AppConnections;
use crate::destination;
use crate::failures;
use crate::forms::{Outcome, input, notice};
use crate::found_offers;
use crate::keyboard;
use crate::kit;
use crate::offer_posts::StartPost;
use crate::promotion_channels::promotion_channels;
use crate::shopee;
use crate::table::scaled;

/// Tells the Ofertas screen that offers were kept, so it reads them again.
pub struct OffersKept;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Items,
    Shops,
}

/// What a search brought back, appended to the list on later pages.
enum Results {
    Items(Vec<SearchedOffer>),
    Shops(Vec<FoundShop>),
}

/// "Criar link" opened on one found item.
struct LinkPanel {
    /// The item's id at Shopee.
    item: String,
    channels: Vec<PromotionChannel>,
    busy: bool,
    outcome: Option<Outcome>,
    /// What the link created breaks or may break.
    warnings: Vec<String>,
    /// The short link created, for "Copiar", and its id, for "Criar post".
    tagged: Option<(RecordId, String)>,
}

pub struct ShopeeSearch {
    keyword: Entity<InputState>,
    category: Entity<InputState>,
    mode: Mode,
    order: OfferOrder,
    /// The shop the item search is narrowed to.
    shop: Option<FoundShop>,
    connection: Option<ConnectionState>,
    items: Vec<SearchedOffer>,
    shops: Vec<FoundShop>,
    /// When the items' prices were read.
    searched_at: Timestamp,
    /// The last page read, 0 before a search.
    page: u32,
    more: bool,
    busy: bool,
    /// Numbers each search, so a slow one never lands over a newer one.
    searches: u64,
    outcome: Option<Outcome>,
    link: Option<LinkPanel>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OffersKept> for ShopeeSearch {}

impl EventEmitter<StartPost> for ShopeeSearch {}

impl ShopeeSearch {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keyword = input("O que procurar, como fone bluetooth", window, cx);
        let category = input("Número ou link da categoria", window, cx);
        let subscriptions = [&keyword, &category]
            .into_iter()
            .map(|field| {
                cx.subscribe_in(field, window, |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.search(1, window, cx);
                    }
                })
            })
            .collect();
        let mut search = Self {
            keyword,
            category,
            mode: Mode::Items,
            order: OfferOrder::default(),
            shop: None,
            connection: None,
            items: Vec::new(),
            shops: Vec::new(),
            searched_at: Utc::now(),
            page: 0,
            more: false,
            busy: false,
            searches: 0,
            outcome: None,
            link: None,
            _subscriptions: subscriptions,
        };
        search.refresh(cx);
        search
    }

    /// Reads the Connection's state again, off the UI thread because the
    /// system store may ask to be unlocked.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let connections = cx.global::<AppConnections>().0.clone();
        let reading = cx
            .background_executor()
            .spawn(async move { connections.state(Connection::ShopeeAffiliates) });
        cx.spawn(async move |this, cx| {
            let state = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.connection = Some(state);
                cx.notify();
            });
        })
        .detach();
    }

    fn off(&self) -> Option<&'static str> {
        self.connection.as_ref().and_then(shopee::search_off)
    }

    /// Searches for page `page`: the first replaces the list, the next ones
    /// add to it.
    fn search(&mut self, page: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.off().is_some() || self.connection.is_none() {
            return;
        }
        let (Some(catalog), Some(source)) = (catalog::catalog(cx), shopee::adapter(cx)) else {
            return;
        };
        let keyword = self.keyword.read(cx).value().trim().to_owned();
        let category = self.category.read(cx).value().trim().to_owned();
        if self.mode == Mode::Shops && keyword.is_empty() {
            self.outcome = Some(Outcome::Failed("Digite parte do nome da loja.".into()));
            cx.notify();
            return;
        }
        if self.mode == Mode::Items
            && keyword.is_empty()
            && category.is_empty()
            && self.shop.is_none()
        {
            self.outcome = Some(Outcome::Failed(
                "Digite o que procurar, uma categoria ou escolha uma loja.".into(),
            ));
            cx.notify();
            return;
        }
        let mode = self.mode;
        let search = OfferSearch {
            keyword: keyword.clone(),
            category: (!category.is_empty()).then_some(category),
            shop: self.shop.as_ref().map(|shop| shop.id.clone()),
            order: self.order,
            page,
        };
        self.searches += 1;
        let searching = self.searches;
        self.busy = true;
        self.outcome = None;
        let working = cx.background_executor().spawn(async move {
            match mode {
                Mode::Items => catalog
                    .search_offers(source.as_ref(), &search)
                    .await
                    .map(|found| (Results::Items(found.items), found.more))
                    .map_err(|error| reading(&error)),
                Mode::Shops => source
                    .search_shops(&keyword, page)
                    .map(|found| (Results::Shops(found.items), found.more))
                    .map_err(|error| shopee::failure(&error)),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = working.await;
            let _ = this.update(cx, |this, cx| {
                if this.searches != searching {
                    return;
                }
                this.busy = false;
                match found {
                    Ok((results, more)) => {
                        if page == 1 {
                            this.items.clear();
                            this.shops.clear();
                        }
                        this.searched_at = Utc::now();
                        match results {
                            Results::Items(items) => this.items.extend(items),
                            Results::Shops(shops) => this.shops.extend(shops),
                        }
                        this.page = page;
                        this.more = more;
                    }
                    Err(text) => this.outcome = Some(Outcome::Failed(text.into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Keeps `offers` as Supplier Offers, then marks the list again.
    fn keep(&mut self, offers: Vec<FoundOffer>, cx: &mut Context<Self>) {
        let Some(catalog) = catalog::catalog(cx) else {
            return;
        };
        let listed: Vec<FoundOffer> = self.items.iter().map(|item| item.found.clone()).collect();
        self.searches += 1;
        let searching = self.searches;
        self.busy = true;
        self.outcome = None;
        let working = cx.background_executor().spawn(async move {
            found_offers::keep(&catalog, ProductSource::ShopeeAffiliate, &offers, listed)
                .await
                .map_err(|error| reading(&error))
        });
        cx.spawn(async move |this, cx| {
            let kept = working.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match kept {
                    Ok((report, items)) => {
                        if this.searches == searching {
                            this.items = items;
                        }
                        this.outcome = Some(Outcome::Done(found_offers::kept_text(&report).into()));
                        cx.emit(OffersKept);
                    }
                    Err(text) => this.outcome = Some(Outcome::Failed(text.into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens "Criar link" under `item`, reading the Promotion Channels.
    fn open_link(&mut self, item: String, cx: &mut Context<Self>) {
        let Some(channels) = promotion_channels(cx) else {
            return;
        };
        self.link = Some(LinkPanel {
            item: item.clone(),
            channels: Vec::new(),
            busy: true,
            outcome: None,
            warnings: Vec::new(),
            tagged: None,
        });
        let reading = cx
            .background_executor()
            .spawn(async move { channels.channels().await });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this.link.as_mut().filter(|panel| panel.item == item) else {
                    return;
                };
                panel.busy = false;
                match read {
                    Ok(channels) => panel.channels = channels,
                    Err(error) => {
                        panel.outcome = Some(Outcome::Failed(
                            failures::technical("Não consegui ler os canais de divulgação", &error)
                                .into(),
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Creates the short link of `offer` for `channel`.
    fn create_link(
        &mut self,
        offer: FoundOffer,
        channel: PromotionChannel,
        cx: &mut Context<Self>,
    ) {
        let (Some(affiliate), Some(tagger)) =
            (affiliate(cx), tagger(AffiliatePlatform::Shopee, cx))
        else {
            return;
        };
        let Some(panel) = self.link.as_mut() else {
            return;
        };
        panel.busy = true;
        panel.outcome = None;
        panel.warnings.clear();
        panel.tagged = None;
        let item = offer.id.clone();
        let name = channel.name.clone();
        let working = cx.background_executor().spawn(async move {
            create_on_platform(
                &affiliate,
                tagger.as_ref(),
                offer.title,
                offer.link,
                &channel,
            )
            .await
        });
        cx.spawn(async move |this, cx| {
            let created = working.await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this.link.as_mut().filter(|panel| panel.item == item) else {
                    return;
                };
                panel.busy = false;
                match created {
                    Ok(created) => {
                        panel.outcome = Some(Outcome::Done(created_text(&created, &name).into()));
                        panel.warnings = created.warnings.iter().map(warning_text).collect();
                        panel.tagged = Some((created.link.id, created.link.tagged));
                    }
                    Err(error) => {
                        panel.outcome = Some(Outcome::Failed(
                            link_failure(Some(AffiliatePlatform::Shopee), &error).into(),
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy_link(&mut self, link: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        if let Some(panel) = self.link.as_mut() {
            panel.outcome = Some(Outcome::Done("Link copiado.".into()));
        }
        cx.notify();
    }

    fn render_link_panel(&self, offer: &FoundOffer, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.link.as_ref().filter(|panel| panel.item == offer.id)?;
        let t = look(cx).tokens;
        let chips: Vec<AnyElement> = panel
            .channels
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                let (offer, channel) = (offer.clone(), channel.clone());
                Button::new(("shopee-link-channel", index))
                    .label(channel.name.clone())
                    .outline()
                    .small()
                    .disabled(panel.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.create_link(offer.clone(), channel.clone(), cx)
                    }))
                    .into_any_element()
            })
            .collect();
        Some(
            v_flex()
                .gap_2()
                .p_3()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(t.border)
                .bg(t.raised)
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .child("Criar link de afiliado"),
                )
                .child(div().text_xs().text_color(t.text2).child(
                    "Escolha o canal onde vai divulgar: a Shopee devolve o link curto com a \
                     marcação dele, que volta em cada venda.",
                ))
                .child(if chips.is_empty() && !panel.busy {
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child(destination::text(
                            "Nenhum canal ainda: crie um em Divulgação › Canais.",
                            cx,
                        ))
                        .into_any_element()
                } else {
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .children(chips)
                        .into_any_element()
                })
                .children(panel.outcome.as_ref().map(|outcome| notice(outcome, cx)))
                .children(
                    panel
                        .warnings
                        .iter()
                        .map(|warning| kit::info_notice(warning.clone(), cx).into_any_element()),
                )
                .children(panel.tagged.clone().map(|(link, tagged)| {
                    let found = offer.price.map(|price| OfferPrice {
                        price,
                        before: None,
                        seen_at: self.searched_at,
                    });
                    let image = offer.image.clone();
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .truncate()
                                .child(tagged.clone()),
                        )
                        .child(
                            Button::new("copy-shopee-link")
                                .label("Copiar")
                                .primary()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_link(tagged.clone(), cx)
                                })),
                        )
                        .child(
                            Button::new("post-shopee-link")
                                .label("Criar post")
                                .outline()
                                .small()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(StartPost {
                                        link,
                                        platform: AffiliatePlatform::Shopee,
                                        found,
                                        image: image.clone(),
                                    })
                                })),
                        )
                }))
                .child(
                    h_flex().child(
                        Button::new("close-shopee-link")
                            .label("Fechar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.link = None;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
        )
    }

    fn show_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.page = 0;
            self.more = false;
            self.outcome = None;
            cx.notify();
        }
    }

    fn view_shop(&mut self, shop: FoundShop, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Items;
        self.shop = Some(shop);
        self.keyword
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.search(1, window, cx);
    }

    fn render_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let off = self.off().is_some() || self.connection.is_none();
        let mode = |value: Mode, label: &'static str, id: &'static str| {
            let on = self.mode == value;
            Button::new(id)
                .label(label)
                .small()
                .map(|button| {
                    if on {
                        button.primary()
                    } else {
                        button.outline()
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| this.show_mode(value, cx)))
        };
        let order = |value: OfferOrder| {
            let on = self.order == value;
            Button::new(("order", value as usize))
                .label(found_offers::order_name(value))
                .small()
                .map(|button| if on { button.primary() } else { button.ghost() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.order = value;
                    cx.notify();
                }))
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(mode(Mode::Items, "Produtos", "mode-items"))
                    .child(mode(Mode::Shops, "Lojas", "mode-shops"))
                    .child(
                        div()
                            .w(scaled(330.))
                            .child(Input::new(&self.keyword).small()),
                    )
                    .when(self.mode == Mode::Items, |row| {
                        row.child(
                            div()
                                .w(scaled(260.))
                                .child(Input::new(&self.category).small()),
                        )
                    })
                    .child(
                        Button::new("search-shopee")
                            .label("Buscar")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(off || self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.search(1, window, cx)),
                            ),
                    ),
            )
            .when(self.mode == Mode::Items, |controls| {
                controls.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .text_color(look(cx).tokens.text2)
                                .child("Ordem:"),
                        )
                        .children(OfferOrder::ALL.map(order))
                        .children(self.shop.as_ref().map(|shop| {
                            h_flex()
                                .gap_1()
                                .items_center()
                                .ml_2()
                                .child(kit::tag(
                                    format!("Só da loja {}", shop.name),
                                    look(cx).tokens.accent_text,
                                    cx,
                                ))
                                .child(
                                    Button::new("clear-shop")
                                        .label("Todas as lojas")
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.shop = None;
                                            cx.notify();
                                        })),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    fn render_item(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let item = &self.items[index];
        let found = &item.found;
        let mut actions = vec![found_offers::keep_action(
            index,
            item,
            self.busy,
            |this: &mut Self, offers, cx| this.keep(offers, cx),
            cx,
        )];
        let linkable = tagger(AffiliatePlatform::Shopee, cx).is_some();
        let opened = self
            .link
            .as_ref()
            .is_some_and(|panel| panel.item == found.id);
        if linkable && !opened {
            let item_id = found.id.clone();
            actions.push(
                Button::new(("open-shopee-link", index))
                    .label("Criar link")
                    .ghost()
                    .small()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open_link(item_id.clone(), cx)),
                    )
                    .into_any_element(),
            );
        }
        let panel = self.render_link_panel(found, cx);
        found_offers::item_card("shopee-item-link", index, item, true, actions, panel, cx)
    }

    fn render_shop(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let shop = &self.shops[index];
        let link = shop.link.clone();
        let mut facts = Vec::new();
        if let Some(commission) = shop.commission {
            facts.push(format!("comissão {}", commission.to_pt_br()));
        }
        if let Some(rating) = shop.rating.filter(|rating| !rating.is_zero()) {
            facts.push(format!("nota {}", found_offers::stars_text(rating)));
        }
        let chosen = shop.clone();
        h_flex()
            .gap_3()
            .items_center()
            .justify_between()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_0p5()
                    .child(div().font_medium().child(shop.name.clone()))
                    .when(!facts.is_empty(), |column| {
                        column.child(div().text_xs().text_color(t.text2).child(facts.join(" · ")))
                    })
                    .child(keyboard::stop(
                        div()
                            .id(("shopee-shop-link", index))
                            .text_xs()
                            .text_color(t.accent_text)
                            .truncate()
                            .cursor_pointer()
                            .child(link.clone())
                            .on_click(move |_, _, cx| cx.open_url(&link)),
                    )),
            )
            .child(
                Button::new(("view-shop", index))
                    .label("Ver produtos")
                    .outline()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view_shop(chosen.clone(), window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_results(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.page == 0 {
            return None;
        }
        let t = look(cx).tokens;
        let count = match self.mode {
            Mode::Items => self.items.len(),
            Mode::Shops => self.shops.len(),
        };
        let pending: Vec<FoundOffer> = self
            .items
            .iter()
            .filter(|item| item.keeping_adds())
            .map(|item| item.found.clone())
            .collect();
        let list = v_flex()
            .gap_2()
            .when(count == 0, |list| {
                list.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child("A Shopee não achou nada com essa busca."),
                )
            })
            .when(self.mode == Mode::Items && count > 0, |list| {
                list.child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().text_xs().text_color(t.text2).child(
                            "A Shopee não diz quanto custa a entrega até você: a oferta guardada \
                             entra com frete zero. Registre o mesmo link à mão com o frete para \
                             corrigir.",
                        ))
                        .when(!pending.is_empty(), |row| {
                            let count = pending.len();
                            row.child(
                                Button::new("keep-all")
                                    .label(format!("Guardar todas ({count})"))
                                    .outline()
                                    .small()
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.keep(pending.clone(), cx)
                                    })),
                            )
                        }),
                )
            })
            .map(|list| match self.mode {
                Mode::Items => list.children((0..count).map(|index| self.render_item(index, cx))),
                Mode::Shops => list.children((0..count).map(|index| self.render_shop(index, cx))),
            })
            .when(self.more, |list| {
                let next = self.page + 1;
                list.child(
                    Button::new("more-results")
                        .label("Mais resultados")
                        .ghost()
                        .small()
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.search(next, window, cx)),
                        ),
                )
            });
        Some(list.into_any_element())
    }
}

impl Render for ShopeeSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(kit::section_heading("Buscar na Shopee"))
            .children(self.off().map(|why| kit::info_notice(why, cx)))
            .child(self.render_controls(cx))
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .children(self.render_results(cx))
    }
}

/// Why a search or a keep failed, as the owner reads it.
fn reading(error: &CatalogError) -> String {
    match error {
        CatalogError::Platform(error) => shopee::failure(error),
        error => catalog::failure(error),
    }
}
