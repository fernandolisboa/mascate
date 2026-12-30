//! Painel (#28): how the business is doing in a period. Revenue, the
//! Realized Margin and the Orders come from Commerce's sales summary (ADR
//! 0020); the margin by Product and by category, the Mercado Pago's money
//! and the sales volume against its limit are summed up by Finance, fed
//! with each sale's lines, the Listings' Products and categories, and each
//! Order's Money Releases (ADR 0026); the capital in stock is Inventory's,
//! at the Average Cost. Next to the margin, the period's approved and paid
//! affiliate Commissions, read from Affiliate and summed by Finance (#81),
//! less the period's Promotion Spends from the Marketing (#196), and each
//! linked Product's sale margin against its Commissions (#86).
//! Under the figures, the period's sales and margin by Sales Channel
//! (#127).

use std::collections::BTreeMap;
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

use chrono::NaiveDate;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Entity, Subscription, Window, div};
use mascate_affiliate::{Affiliate, CommissionStatus};
use mascate_catalog::Catalog;
use mascate_commerce::{Listings, Orders, Sale, SalesPeriod, SalesSummary};
use mascate_finance::{
    CommissionIncome, EarnedCommission, MarginOrder, MarginReport, MarginRow, MoneyRelease,
    ReleaseSummary, SoldLine, SoldProduct, Taxes, VolumeCheck,
};
use mascate_inventory::Inventory;
use mascate_kernel::{Currency, Money, RecordId, SalesChannelKind, Timestamp};
use mascate_marketing::{ProductAds, PromotionSpends};

use crate::ads::{self, AdsSyncs};
use crate::affiliate::{self, CommissionChanges};
use crate::appearance::{Tokens, look};
use crate::catalog::{self, NO_DATABASE};
use crate::controls::Button;
use crate::destination::{self, Destination};
use crate::failures;
use crate::finance::{self, VolumeSources};
use crate::forms::{Outcome, day_text, notice};
use crate::kit::{self, figure};
use crate::layout;
use crate::listings::{self, listings};
use crate::orders::{self, OrderSyncs};
use crate::parts::Place;
use crate::parts::ScreenParts;
use crate::preferences;
use crate::pricing;
use crate::promotion_spends;
use crate::resell_or_promote::{self, Compared};
use crate::sales::{margin_caveats, orders_text, summed_margin_text};
use crate::span::{SpanChanged, SpanPicker};
use crate::stock;
use crate::table::{
    action_cell, count_cell, margin_cell, money_cell, row_name, table_heading, table_row,
    with_figures,
};
use crate::work_context::WorkContext;

/// What a read of the dashboard brings.
struct Snapshot {
    summary: SalesSummary,
    by_channel: Vec<(SalesChannelKind, SalesSummary)>,
    lines: Vec<SoldLine>,
    capital: Money,
    units: i64,
    /// Each channel's wallet: the Mercado Pago always, the others once they
    /// hold a sale's money.
    releases: Vec<(SalesChannelKind, ReleaseSummary)>,
    volume: VolumeCheck,
    commissions: Vec<CommissionIncome>,
    /// The linked Products, reselling against promoting (#86).
    compared: Compared,
}

/// What reading a period's sales line by line needs (#28, #86).
pub(crate) struct SaleSources {
    orders: Arc<Orders>,
    taxes: Arc<Taxes>,
    listings: Arc<Listings>,
    catalog: Arc<Catalog>,
    product_ads: Option<Arc<ProductAds>>,
}

/// A period's sales, each line as Finance sums it up, with the Products'
/// names.
pub(crate) struct SoldPeriod {
    pub period: SalesPeriod,
    pub lines: Vec<SoldLine>,
    pub names: BTreeMap<RecordId, String>,
}

impl SaleSources {
    pub(crate) fn of(cx: &App) -> Option<Self> {
        Some(Self {
            orders: orders::orders(cx)?,
            taxes: pricing::taxes(cx)?,
            listings: listings(cx)?,
            catalog: catalog::catalog(cx)?,
            product_ads: ads::product_ads(cx),
        })
    }

    /// The sales of `during` that `context` shows, line by line.
    pub(crate) async fn read(
        &self,
        during: Range<Timestamp>,
        context: WorkContext,
    ) -> Result<SoldPeriod, String> {
        let tax = self
            .taxes
            .rate()
            .await
            .map_err(|e| failures::technical("Não consegui ler a alíquota de imposto", &e))?;
        let ad_costs = ads::costs(self.product_ads.as_deref()).await?;
        let period = self
            .orders
            .sales(tax, during, &ad_costs)
            .await
            .map_err(|e| orders::failure(&e))?;
        let period = context.sales_in(&period);
        let sold_as = SoldAs::read(&self.listings, &self.catalog).await?;
        let lines = period
            .sales
            .iter()
            .flat_map(|sale| sold_lines(sale, &sold_as))
            .collect();
        Ok(SoldPeriod {
            period,
            lines,
            names: sold_as.products,
        })
    }
}

/// What the dashboard reads from the rest of the app.
struct Sources {
    sales: SaleSources,
    inventory: Arc<Inventory>,
    volume: VolumeSources,
    affiliate: Arc<Affiliate>,
    promotion_spends: Arc<PromotionSpends>,
}

impl Sources {
    fn of(cx: &App) -> Option<Self> {
        Some(Self {
            sales: SaleSources::of(cx)?,
            inventory: stock::inventory(cx)?,
            volume: VolumeSources::of(cx)?,
            affiliate: affiliate::affiliate(cx)?,
            promotion_spends: promotion_spends::promotion_spends(cx)?,
        })
    }
}

/// The Painel of `during`, the time of `days`, in `context`: its Sales
/// Channel's sales and wallet, its affiliate Platform's Commissions less
/// its part of the Promotion Spends, and the stock, which belongs to every
/// context.
async fn read(
    sources: Sources,
    during: Range<Timestamp>,
    days: RangeInclusive<NaiveDate>,
    context: WorkContext,
) -> Result<Snapshot, String> {
    let sold = sources.sales.read(during.clone(), context).await?;
    let summary = SalesSummary::of(&sold.period, Currency::Brl)
        .map_err(|_| failures::mixed_currencies("vendas"))?;
    let by_channel = SalesSummary::by_channel(&sold.period, Currency::Brl)
        .map_err(|_| failures::mixed_currencies("vendas"))?;
    let stock = sources
        .inventory
        .stock()
        .await
        .map_err(|e| stock::inventory_failure(&e))?;
    let capital = stock
        .value()
        .into_iter()
        .find(|value| value.currency() == Currency::Brl)
        .unwrap_or(Money::zero(Currency::Brl));
    let mut releases = Vec::new();
    for channel in SalesChannelKind::ALL
        .into_iter()
        .filter(|&channel| context.shows_channel(channel))
    {
        let payments: Vec<MoneyRelease> = sources
            .sales
            .orders
            .money_releases(channel)
            .await
            .map_err(|e| orders::failure(&e))?
            .into_iter()
            .map(|payment| MoneyRelease {
                amount: payment.amount,
                released: payment.released,
                on: payment.release_at,
            })
            .collect();
        // The Mercado Pago shows even empty, for the money it will hold.
        if payments.is_empty() && channel != SalesChannelKind::MercadoLivre {
            continue;
        }
        let summary = ReleaseSummary::of(&payments, during.clone(), Currency::Brl)
            .map_err(|_| failures::mixed_currencies(&format!("valores {}", wallet(channel).of)))?;
        releases.push((channel, summary));
    }
    let mut commissions = resell_or_promote::earned(&sources.affiliate, during).await?;
    let spends = sources
        .promotion_spends
        .spent(days)
        .await
        .map_err(|e| failures::technical("Não consegui ler o gasto com divulgação", &e))?;
    let links = sources
        .affiliate
        .links()
        .await
        .map_err(|e| affiliate::failure(&e))?;
    let spent: Vec<Money> = context
        .spends_in(&spends, &commissions, &links)
        .into_iter()
        .map(|spend| spend.amount)
        .collect();
    commissions.retain(|commission| context.shows_platform(commission.platform));
    let earned: Vec<EarnedCommission> = commissions
        .iter()
        .map(|commission| EarnedCommission {
            amount: commission.amount,
            paid: commission.status == CommissionStatus::Paid,
        })
        .collect();
    let compared =
        resell_or_promote::compare_linked(&sources.affiliate, &sold, &commissions, context).await?;
    Ok(Snapshot {
        summary,
        by_channel,
        lines: sold.lines,
        capital,
        units: stock.units(),
        releases,
        volume: finance::volume(&sources.volume).await?,
        commissions: CommissionIncome::of(&earned, &spent),
        compared,
    })
}

/// A listing by its channel and the channel's id of the listing and of the
/// variation.
type ListingKey = (SalesChannelKind, String, Option<String>);

/// What a listing sold as: its Product and the name of its category.
type ListedAs = (Option<RecordId>, Option<String>);

/// What each listing sold as.
struct SoldAs {
    listings: BTreeMap<ListingKey, ListedAs>,
    products: BTreeMap<RecordId, String>,
}

impl SoldAs {
    async fn read(listings: &Listings, catalog: &Catalog) -> Result<Self, String> {
        let mut names = BTreeMap::new();
        for channel in SalesChannelKind::ALL {
            let named = listings
                .category_names(channel)
                .await
                .map_err(|e| listings::failure(&e))?;
            names.insert(channel, named);
        }
        let products = catalog
            .products()
            .await
            .map_err(|e| catalog::failure(&e))?
            .into_iter()
            .map(|product| (product.id, product.name))
            .collect();
        let listings = listings
            .listings()
            .await
            .map_err(|e| listings::failure(&e))?
            .into_iter()
            .map(|listing| {
                let category = listing
                    .listed
                    .category
                    .as_ref()
                    .and_then(|id| names.get(&listing.channel)?.get(id).cloned());
                let variation = listing.listed.variation.map(|variation| variation.id);
                (
                    (listing.channel, listing.listed.id, variation),
                    (listing.product, category),
                )
            })
            .collect();
        Ok(Self { listings, products })
    }
}

/// Each line of `sale` as Finance sums it up: its Product, or the title
/// sold for a listing without one, and its listing's category.
fn sold_lines(sale: &Sale, sold_as: &SoldAs) -> Vec<SoldLine> {
    sale.order
        .lines
        .iter()
        .zip(&sale.lines)
        .map(|(line, share)| {
            let key = (
                sale.order.channel,
                share.item.clone(),
                share.variation.clone(),
            );
            let (product, category) = sold_as.listings.get(&key).cloned().unwrap_or_default();
            let name = product
                .and_then(|id| sold_as.products.get(&id).cloned())
                .unwrap_or_else(|| line.sold.title.clone());
            SoldLine {
                order: sale.order.sold.id.clone(),
                product: SoldProduct { id: product, name },
                category,
                units: share.units,
                revenue: share.revenue,
                deductions: Money::new(
                    share.fees.amount() + share.tax.amount(),
                    share.revenue.currency(),
                ),
                cost: share.cost,
            }
        })
        .collect()
}

pub struct DashboardScreen {
    span: Entity<SpanPicker>,
    order: MarginOrder,
    snapshot: Option<Snapshot>,
    report: Option<MarginReport>,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    outcome: Option<Outcome>,
    _subscriptions: Vec<Subscription>,
}

impl DashboardScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let span = cx.new(|cx| SpanPicker::new(window, cx));
        // Each Order Sync brings Orders, their Fees and their Money
        // Releases; each Sync of Product Ads, what the ads cost; each change
        // to the Commissions, what affiliation earned.
        let subscriptions = vec![
            cx.observe_global::<OrderSyncs>(Self::refresh),
            cx.observe_global::<AdsSyncs>(Self::refresh),
            cx.observe_global::<CommissionChanges>(Self::refresh),
            cx.subscribe(&span, |this, _, _: &SpanChanged, cx| this.refresh(cx)),
        ];
        let mut screen = Self {
            span,
            order: MarginOrder::default(),
            snapshot: None,
            report: None,
            reads: 0,
            loaded: false,
            outcome: None,
            _subscriptions: subscriptions,
        };
        screen.refresh(cx);
        screen
    }

    /// Reads the period again, as when the screen comes into view.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(sources) = Sources::of(cx) else {
            return;
        };
        let during = self.span.read(cx).during();
        let days = self.span.read(cx).days();
        let context = preferences::work_context(cx);
        self.reads += 1;
        let read_number = self.reads;
        let reading = cx
            .background_executor()
            .spawn(async move { read(sources, during, days, context).await });
        cx.spawn(async move |this, cx| {
            let read_back = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads != read_number {
                    return;
                }
                this.loaded = true;
                match read_back {
                    Ok(snapshot) => {
                        this.outcome = None;
                        this.snapshot = Some(snapshot);
                        this.sort(this.order);
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sort(&mut self, order: MarginOrder) {
        self.order = order;
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        match MarginReport::of(&snapshot.lines, Currency::Brl, order) {
            Ok(report) => self.report = Some(report),
            Err(_) => {
                self.report = None;
                self.outcome = Some(Outcome::Failed(failures::mixed_currencies("vendas").into()));
            }
        }
    }

    /// The period's figures; a Work Context that only promotes has no
    /// sales to show.
    fn render_figures(&self, snapshot: &Snapshot, cx: &App) -> AnyElement {
        let t = look(cx).tokens;
        let sells = preferences::work_context(cx).sells();
        let summary = &snapshot.summary;
        let margin = summed_margin_text(summary.margin.as_ref(), summary.margin_lacks_cost());
        let margin_ink = match &summary.margin {
            Some(found) if found.amount.is_negative() => t.danger,
            _ => t.text,
        };
        let caveats = if sells {
            margin_caveats(summary)
        } else {
            Vec::new()
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_3()
                    .when(sells, |figures| {
                        figures
                            .child(figure("Receita", summary.revenue.to_pt_br(), &t))
                            .child(figure("Margem realizada", margin, &t).text_color(margin_ink))
                    })
                    .children(commission_figures(&snapshot.commissions, &t))
                    .when(sells, |figures| {
                        figures.child(figure("Pedidos", summary.orders.to_string(), &t))
                    })
                    .child(
                        figure("Capital em estoque", snapshot.capital.to_pt_br(), &t).child(
                            div()
                                .text_xs()
                                .text_color(t.text2)
                                .child(units_text(snapshot.units)),
                        ),
                    ),
            )
            .children(caveats.into_iter().map(|text| {
                div()
                    .text_sm()
                    .text_color(t.text2)
                    .child(destination::text(text, cx))
            }))
            .child(div().text_xs().text_color(t.text2).child(destination::text(
                "Comissões de afiliado: as aprovadas e pagas das vendas do período, na moeda da \
                 plataforma e sem conversão; estornos e vendas canceladas ficam fora. Resultado \
                 da afiliação: as comissões menos o gasto com divulgação lançado em Divulgação › Gastos \
                 para os mesmos dias, na mesma moeda. O detalhe fica em Afiliação. Capital em \
                 estoque: as unidades de hoje pelo custo médio, qualquer que seja o período.",
                cx,
            )))
            .into_any_element()
    }

    fn render_margins(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(report) = &self.report else {
            return div().into_any_element();
        };
        let t = look(cx).tokens;
        let orders = [
            (MarginOrder::Margin, "Menor margem"),
            (MarginOrder::Percent, "Menor margem %"),
            (MarginOrder::Revenue, "Maior receita"),
            (MarginOrder::Name, "Nome"),
        ];
        let sorting = h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(div().text_sm().text_color(t.text2).child("Ordenar por"))
            .children(orders.into_iter().enumerate().map(|(at, (order, name))| {
                let button = Button::new(("order", at))
                    .label(name)
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sort(order);
                        cx.notify();
                    }));
                if order == self.order {
                    button.primary()
                } else {
                    button.ghost()
                }
            }));
        if report.by_product.is_empty() {
            return v_flex()
                .gap_3()
                .child(kit::section_heading("Margem por produto e categoria"))
                .child(kit::empty_state(
                    "Nenhuma venda neste período. As vendas chegam pelo Sync de pedidos de \
                     cada canal de venda conectado.",
                    vec![destination::button(
                        "go-orders",
                        "Ver pedidos",
                        Destination::Place(Place::Orders),
                    )],
                    cx,
                ))
                .into_any_element();
        }
        let products = report.by_product.iter().map(|row| {
            let name = match row.of.id {
                Some(_) => row.of.name.clone(),
                None => format!("{} (anúncio sem produto)", row.of.name),
            };
            margin_row(name, row, &t, cx)
        });
        let categories = report.by_category.iter().map(|row| {
            let name = row
                .of
                .clone()
                .unwrap_or_else(|| "Categoria desconhecida".into());
            margin_row(name, row, &t, cx)
        });
        v_flex()
            .gap_3()
            .child(kit::section_heading("Margem por produto"))
            .child(sorting)
            .child(
                v_flex()
                    .gap_2()
                    .child(margin_header("Produto", &t))
                    .children(products),
            )
            .child(kit::section_heading("Margem por categoria"))
            .child(
                v_flex()
                    .gap_2()
                    .child(margin_header("Categoria do anúncio", &t))
                    .children(categories),
            )
            .child(div().text_xs().text_color(t.text2).child(
                "A margem de cada linha é a realizada: receita menos tarifas, Product Ads, \
                 imposto e custo. Num pedido com mais de um item, receita, tarifas e imposto se \
                 dividem pelo valor de cada item. Vendas sem custo ficam fora da margem; a \
                 categoria é a do anúncio no seu canal de venda, lida no Sync de anúncios.",
            ))
            .into_any_element()
    }

    /// Each Sales Channel that sold in the period, with its revenue and
    /// margin; nothing while none sold.
    fn render_channels(&self, snapshot: &Snapshot, cx: &App) -> Option<AnyElement> {
        if snapshot.by_channel.is_empty() {
            return None;
        }
        let t = look(cx).tokens;
        let header = with_figures(
            table_heading(&t),
            LEAST_CHANNEL,
            "Canal de venda",
            [
                count_cell("Pedidos"),
                money_cell("Receita"),
                margin_cell().child("Margem"),
                action_cell(PROVISIONAL_WIDTH),
            ],
        );
        let rows = snapshot.by_channel.iter().map(|(channel, summary)| {
            let margin = summed_margin_text(summary.margin.as_ref(), summary.margin_lacks_cost());
            let loses = summary
                .margin
                .as_ref()
                .is_some_and(|margin| margin.amount.is_negative());
            let tag = (summary.provisional > 0).then(|| {
                kit::tag(
                    format!("provisória em {}", orders_text(summary.provisional)),
                    t.accent_text,
                    cx,
                )
            });
            with_figures(
                table_row(&t).when(loses, |line| line.border_color(t.danger)),
                LEAST_CHANNEL,
                div().font_medium().child(channel.name()),
                [
                    count_cell(summary.orders.to_string()),
                    money_cell(summary.revenue.to_pt_br()),
                    margin_cell()
                        .font_semibold()
                        .text_color(if loses { t.danger } else { t.text })
                        .child(margin),
                    action_cell(PROVISIONAL_WIDTH).children(tag),
                ],
            )
        });
        Some(
            v_flex()
                .gap_3()
                .child(kit::section_heading("Por canal de venda"))
                .child(v_flex().gap_2().child(header).children(rows))
                .child(div().text_xs().text_color(t.text2).child(
                    "A margem de cada canal é a realizada dos seus pedidos, com as tarifas que o \
                     canal faturou; enquanto ele não fatura, a tarifa é a estimada e a margem \
                     fica provisória. O Product Ads que nenhuma venda levou entra só na margem \
                     do período.",
                ))
                .into_any_element(),
        )
    }

    fn render_releases(&self, snapshot: &Snapshot, cx: &App) -> Vec<AnyElement> {
        let t = look(cx).tokens;
        snapshot
            .releases
            .iter()
            .map(|(channel, releases)| {
                let wallet = wallet(*channel);
                let mut column = v_flex()
                    .gap_3()
                    .child(kit::section_heading(wallet.name))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_3()
                            .child(figure("A liberar", releases.pending.to_pt_br(), &t))
                            .child(figure(
                                "Liberado no período",
                                releases.released.to_pt_br(),
                                &t,
                            )),
                    );
                let mut next: Vec<String> = releases
                    .schedule
                    .iter()
                    .map(|(day, amount)| format!("{}: {}", day_text(*day), amount.to_pt_br()))
                    .collect();
                if !releases.undated.amount().is_zero() {
                    next.push(format!(
                        "sem data ainda ({}): {}",
                        wallet.undated,
                        releases.undated.to_pt_br()
                    ));
                }
                if !next.is_empty() {
                    column = column.child(
                        div()
                            .text_sm()
                            .child(format!("Quando cai: {}.", next.join(" · "))),
                    );
                }
                column
                    .child(div().text_xs().text_color(t.text2).child(wallet.note))
                    .into_any_element()
            })
            .collect()
    }

    fn render_volume(&self, volume: &VolumeCheck, cx: &App) -> AnyElement {
        let t = look(cx).tokens;
        let text = format!(
            "Vendas dos últimos 12 meses: {} de um limite de {} (Configurações › Vendas › Finanças).",
            volume.sold.to_pt_br(),
            volume.limit.to_pt_br()
        );
        let row = h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .text_sm()
            .child(div().min_w_0().child(destination::text(text, cx)));
        if volume.passed() {
            row.child(kit::tag("passou do limite", t.accent_text, cx))
                .child(destination::text("veja o lembrete em Hoje", cx))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}

/// The period's earned Commissions, one figure per currency, each followed
/// by what is left after the Promotion Spends when something was spent;
/// none earned shows as zero reais.
fn commission_figures(income: &[CommissionIncome], t: &Tokens) -> Vec<Div> {
    let several = income.len() > 1;
    if income.is_empty() {
        return vec![figure(
            "Comissões de afiliado",
            Money::zero(Currency::Brl).to_pt_br(),
            t,
        )];
    }
    let label = |name: &str, income: &CommissionIncome| {
        if several {
            format!("{name} em {}", income.currency.code())
        } else {
            name.to_owned()
        }
    };
    income
        .iter()
        .flat_map(|income| {
            let earned = figure(
                label("Comissões de afiliado", income),
                income.earned().to_pt_br(),
                t,
            )
            .child(div().text_xs().text_color(t.text2).child(format!(
                "aprovadas {} · pagas {}",
                income.approved.to_pt_br(),
                income.paid.to_pt_br()
            )));
            let net = (!income.spent.amount().is_zero()).then(|| {
                let ink = if income.net().is_negative() {
                    t.danger
                } else {
                    t.text
                };
                figure(
                    label("Resultado da afiliação", income),
                    income.net().to_pt_br(),
                    t,
                )
                .text_color(ink)
                .child(div().text_xs().text_color(t.text2).child(format!(
                    "comissões menos {} de gasto com divulgação",
                    income.spent.to_pt_br()
                )))
            });
            std::iter::once(earned).chain(net)
        })
        .collect()
}

fn margin_header(first: &'static str, t: &Tokens) -> AnyElement {
    with_figures(
        table_heading(t),
        LEAST_NAME,
        first,
        [
            count_cell("Pedidos"),
            count_cell("Unidades"),
            money_cell("Receita"),
            margin_cell().child("Margem"),
            action_cell(LOSES_WIDTH),
        ],
    )
    .into_any_element()
}

/// One Product or category, marked when it loses money.
fn margin_row<K>(name: String, row: &MarginRow<K>, t: &Tokens, cx: &App) -> AnyElement {
    let margin = summed_margin_text(row.margin.as_ref(), row.margin_lacks_cost());
    with_figures(
        table_row(t).when(row.loses(), |line| line.border_color(t.danger)),
        LEAST_NAME,
        row_name(name),
        [
            count_cell(row.orders.to_string()),
            count_cell(row.units.to_string()),
            money_cell(row.revenue.to_pt_br()),
            margin_cell()
                .font_semibold()
                .text_color(if row.loses() { t.danger } else { t.text })
                .child(margin),
            action_cell(LOSES_WIDTH)
                .children(row.loses().then(|| kit::tag("dá prejuízo", t.danger, cx))),
        ],
    )
    .into_any_element()
}

/// The least room for a Product's or category's name beside its figures.
const LEAST_NAME: f32 = 320.;
/// The least room for a Sales Channel's name.
const LEAST_CHANNEL: f32 = 120.;
/// Room for "provisória em 12 pedidos".
const PROVISIONAL_WIDTH: f32 = 200.;
/// Room for "dá prejuízo".
const LOSES_WIDTH: f32 = 96.;

fn units_text(units: i64) -> String {
    match units {
        1 => "1 unidade em estoque".into(),
        units => format!("{units} unidades em estoque"),
    }
}

impl Render for DashboardScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut parts = ScreenParts::new("Painel");
        if orders::orders(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        parts.actions.push(self.span.clone().into_any_element());
        if let Some(outcome) = &self.outcome {
            parts.notices.push(notice(outcome, cx));
        }
        let Some(snapshot) = self.snapshot.take() else {
            if !self.loaded {
                parts
                    .content
                    .push(kit::reading("os números do período", cx).into_any_element());
            }
            return layout::screen(parts, cx);
        };
        parts.content.push(self.render_figures(&snapshot, cx));
        if preferences::work_context(cx).sells() {
            parts.content.push(self.render_volume(&snapshot.volume, cx));
            parts.content.extend(self.render_channels(&snapshot, cx));
            parts.content.push(self.render_margins(cx));
        }
        parts
            .content
            .extend(resell_or_promote::painel_section(&snapshot.compared, cx));
        parts.content.extend(self.render_releases(&snapshot, cx));
        self.snapshot = Some(snapshot);
        layout::screen(parts, cx)
    }
}

/// How the Painel names a channel's wallet and explains its money.
struct Wallet {
    name: &'static str,
    /// "do Mercado Pago", for a sentence.
    of: &'static str,
    /// Why some money has no date yet.
    undated: &'static str,
    note: &'static str,
}

fn wallet(channel: SalesChannelKind) -> Wallet {
    match channel {
        SalesChannelKind::Shopee => Wallet {
            name: "Saldo da Shopee",
            of: "do saldo da Shopee",
            undated: "a Shopee libera quando o pedido é concluído",
            note: "O valor de cada venda da Shopee é o repasse que a Shopee informa para o \
                   pedido, já sem as tarifas, lido depois de cada Sync de pedidos. O repasse \
                   muda até o pedido ser concluído.",
        },
        // Mercado Livre, and any channel whose wallet the app does not read
        // yet.
        _ => Wallet {
            name: "Mercado Pago",
            of: "do Mercado Pago",
            undated: "o Mercado Pago marca depois da entrega",
            note: "O valor de cada venda do Mercado Livre é o líquido que o Mercado Pago \
                   informa para o pagamento, lido depois de cada Sync de pedidos. Outras \
                   entradas da conta do Mercado Pago não entram aqui.",
        },
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use mascate_finance::SalesVolume;
    use mascate_marketing::{
        ChannelKind, NewPromotionChannel, NewPromotionSpend, PromotionChannels,
    };

    use super::*;
    use crate::testing::{
        HOTMART_EARNED, MERCADO_LIVRE_SOLD, SHOPEE_EARNED, SHOPEE_SOLD, Store, brl,
    };

    fn sources(store: &Store) -> Sources {
        let (database, clock, ids) = (&store.database, &store.clock, &store.ids);
        let taxes = Arc::new(Taxes::new(database.clone(), clock.clone(), ids.clone()));
        Sources {
            sales: SaleSources {
                orders: store.orders.clone(),
                taxes: taxes.clone(),
                listings: Arc::new(Listings::new(database.clone(), clock.clone(), ids.clone())),
                catalog: Arc::new(Catalog::new(
                    database.clone(),
                    store.files(),
                    clock.clone(),
                    ids.clone(),
                )),
                product_ads: None,
            },
            inventory: store.inventory.clone(),
            volume: VolumeSources {
                orders: store.orders.clone(),
                taxes,
                volume: Arc::new(SalesVolume::new(
                    database.clone(),
                    clock.clone(),
                    ids.clone(),
                )),
                product_ads: None,
            },
            affiliate: store.affiliate.clone(),
            promotion_spends: Arc::new(PromotionSpends::new(
                database.clone(),
                clock.clone(),
                ids.clone(),
            )),
        }
    }

    fn day(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    /// The Painel of every sale and Commission the store has, in `context`.
    fn painel(store: &Store, context: WorkContext) -> Snapshot {
        block_on(read(
            sources(store),
            Timestamp::MIN_UTC..Timestamp::MAX_UTC,
            day(2000, 1, 1)..=day(2100, 12, 31),
            context,
        ))
        .unwrap()
    }

    fn net(snapshot: &Snapshot) -> Vec<(Money, Money)> {
        snapshot
            .commissions
            .iter()
            .map(|income| (income.spent, income.net()))
            .collect()
    }

    fn earned(snapshot: &Snapshot) -> Vec<Money> {
        snapshot
            .commissions
            .iter()
            .map(CommissionIncome::earned)
            .collect()
    }

    fn channels(snapshot: &Snapshot) -> Vec<SalesChannelKind> {
        snapshot
            .by_channel
            .iter()
            .map(|(channel, _)| *channel)
            .collect()
    }

    #[test]
    fn the_painel_in_all_totals_every_platform() {
        let store = block_on(Store::selling_and_promoting());

        let all = painel(&store, WorkContext::All);

        let everything = block_on(
            sources(&store)
                .sales
                .read(Timestamp::MIN_UTC..Timestamp::MAX_UTC, WorkContext::All),
        )
        .unwrap();
        assert_eq!(
            all.summary,
            SalesSummary::of(&everything.period, Currency::Brl).unwrap()
        );
        assert_eq!(all.summary.revenue, brl(MERCADO_LIVRE_SOLD + SHOPEE_SOLD));
        assert_eq!(all.summary.orders, 2);
        assert_eq!(
            channels(&all),
            [SalesChannelKind::MercadoLivre, SalesChannelKind::Shopee]
        );
        assert_eq!(earned(&all), [brl(HOTMART_EARNED + SHOPEE_EARNED)]);
    }

    #[test]
    fn the_painel_in_a_platform_s_context_totals_only_that_platform() {
        let store = block_on(Store::selling_and_promoting());

        let mercado_livre = painel(&store, WorkContext::MercadoLivre);
        assert_eq!(mercado_livre.summary.revenue, brl(MERCADO_LIVRE_SOLD));
        assert_eq!(mercado_livre.summary.orders, 1);
        assert_eq!(channels(&mercado_livre), [SalesChannelKind::MercadoLivre]);
        assert_eq!(earned(&mercado_livre), []);
        let wallets: Vec<SalesChannelKind> = mercado_livre
            .releases
            .iter()
            .map(|(channel, _)| *channel)
            .collect();
        assert_eq!(wallets, [SalesChannelKind::MercadoLivre]);

        let shopee = painel(&store, WorkContext::Shopee);
        assert_eq!(shopee.summary.revenue, brl(SHOPEE_SOLD));
        assert_eq!(channels(&shopee), [SalesChannelKind::Shopee]);
        assert_eq!(earned(&shopee), [brl(SHOPEE_EARNED)]);
        // The Mercado Pago is Mercado Livre's wallet.
        assert!(shopee.releases.is_empty());

        let hotmart = painel(&store, WorkContext::Hotmart);
        assert_eq!(hotmart.summary.orders, 0);
        assert_eq!(hotmart.summary.revenue, Money::zero(Currency::Brl));
        assert!(hotmart.by_channel.is_empty() && hotmart.releases.is_empty());
        assert_eq!(earned(&hotmart), [brl(HOTMART_EARNED)]);
        // The stock belongs to every context.
        assert_eq!(hotmart.capital, mercado_livre.capital);
    }

    #[test]
    fn the_affiliate_result_is_what_was_earned_less_the_context_s_promotion_spend() {
        let store = block_on(Store::selling_and_promoting());
        let spends = sources(&store).promotion_spends;
        block_on(async {
            let channel = PromotionChannels::new(
                store.database.clone(),
                store.clock.clone(),
                store.ids.clone(),
            )
            .create(&NewPromotionChannel {
                name: "Anúncio na Meta".into(),
                kind: ChannelKind::PaidSocial,
                default_tag: "meta".into(),
                keywords: Vec::new(),
                telegram_chat: None,
            })
            .await
            .unwrap();
            spends
                .record(&NewPromotionSpend {
                    channel: channel.id,
                    first_day: day(2026, 10, 1),
                    last_day: day(2026, 10, 10),
                    amount: brl(50),
                })
                .await
                .unwrap();
        });

        let all = painel(&store, WorkContext::All);
        assert_eq!(earned(&all), [brl(HOTMART_EARNED + SHOPEE_EARNED)]);
        assert_eq!(
            net(&all),
            [(brl(50), brl(HOTMART_EARNED + SHOPEE_EARNED - 50))]
        );
        // Nothing sold through the campaign and it has no link: no
        // Platform's context takes a part of it.
        let hotmart = painel(&store, WorkContext::Hotmart);
        assert_eq!(net(&hotmart), [(brl(0), brl(HOTMART_EARNED))]);
    }
}
