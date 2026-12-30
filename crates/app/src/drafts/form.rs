//! The form of an open Listing Draft: title, category, price, pictures and what
//! each Sales Channel asks for besides.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Entity, div, px};
use mascate_commerce::{
    Condition, CostSource, DraftKind, ListingDraft, MAX_VARIATIONS, MIN_PICTURES, Requirement,
    is_blocked, takes_variations,
};
use mascate_kernel::{ListingType, SalesChannelKind};

use super::wording::{check_text, written_text};
use super::{DraftsSection, Editor};
use crate::appearance::look;
use crate::controls::{Button, Checkbox, Input, Textarea};
use crate::destination;
use crate::forms::notice;
use crate::forms::{record_select, record_slot};
use crate::kit;
use crate::kit::LongText as _;
use crate::listing_copy;
use crate::sales_channels;
use crate::table::scaled;

/// Mercado Livre's Classic and Premium, with the seller's warranty; the
/// other channels have neither.
pub(super) fn takes_listing_type(kind: SalesChannelKind) -> bool {
    kind == SalesChannelKind::MercadoLivre
}

/// The id, in the channel's catalog, of the product a catalog offer joins:
/// the value its product filled first.
pub(super) fn catalog_id(draft: &ListingDraft) -> Option<&str> {
    draft
        .attributes
        .first()
        .map(|attribute| attribute.value.as_str())
        .filter(|id| !id.is_empty())
}

impl DraftsSection {
    pub(super) fn render_editor(
        &self,
        editor: &Editor,
        draft: &ListingDraft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let label = |text: &'static str| div().text_xs().font_medium().child(text);
        let field = |text: &'static str, width: f32, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .w(scaled(width))
                .child(label(text))
                .child(Input::new(input).small())
        };
        let title_length = editor.title.read(cx).value().chars().count();
        let of_channel = sales_channels::of_channel(draft.channel);
        let on_channel = sales_channels::on(draft.channel);
        let choice = |id: &'static str, text: &'static str, on: bool| {
            let button = Button::new(id).label(text).small();
            if on {
                button.primary()
            } else {
                button.outline()
            }
        };

        let category = v_flex()
            .gap_1()
            .child(label("Categoria"))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(div().text_sm().child(match &draft.category {
                        Some(category) => format!("{} ({})", category.name, category.id),
                        None => "Nenhuma ainda".to_owned(),
                    }))
                    .child(
                        Button::new("predict-category")
                            .label("Sugerir pelo título")
                            .ghost()
                            .small()
                            .disabled(self.busy || !sales_channels::is_connected(cx, draft.channel))
                            .on_click(cx.listener(|this, _, window, cx| this.predict(window, cx))),
                    ),
            )
            .children(editor.predictions.as_ref().map(|predictions| {
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .children(predictions.iter().enumerate().map(|(index, prediction)| {
                        let chosen = prediction.clone();
                        Button::new(("prediction", index))
                            .label(prediction.category.name.clone())
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose(chosen.clone(), window, cx)
                            }))
                    }))
            }));

        let listing_type = v_flex().gap_1().child(label("Tipo")).child(
            h_flex()
                .gap_1()
                .child(
                    choice(
                        "type-classic",
                        "Clássico",
                        editor.listing_type == ListingType::Classic,
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.set_type(ListingType::Classic, cx)),
                    ),
                )
                .child(
                    choice(
                        "type-premium",
                        "Premium",
                        editor.listing_type == ListingType::Premium,
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.set_type(ListingType::Premium, cx)),
                    ),
                ),
        );
        let condition = v_flex().gap_1().child(label("Condição")).child(
            h_flex()
                .gap_1()
                .child(
                    choice("condition-new", "Novo", editor.condition == Condition::New).on_click(
                        cx.listener(|this, _, _, cx| this.set_condition(Condition::New, cx)),
                    ),
                )
                .child(
                    choice(
                        "condition-used",
                        "Usado",
                        editor.condition == Condition::Used,
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.set_condition(Condition::Used, cx)),
                    ),
                ),
        );

        let suggestion = match &editor.price_suggestion {
            None => Some(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child("Calculando o preço sugerido…")
                    .into_any_element(),
            ),
            Some(Ok(priced)) => Some(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(div().text_xs().text_color(t.text2).child(format!(
                        "Sugerido: {} para a margem alvo de {} ({}), custo {} {}.",
                        priced.suggested.price.to_pt_br(),
                        priced.target.margin.to_pt_br(),
                        if priced.target.own {
                            "do produto"
                        } else {
                            "padrão"
                        },
                        priced.suggested.cost.to_pt_br(),
                        match priced.cost_from {
                            CostSource::AverageCost => "pelo custo médio do estoque",
                            CostSource::SupplierOffer => "pela oferta mais barata do fornecedor",
                        }
                    )))
                    .child(
                        Button::new("use-suggested-price")
                            .label("Usar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.use_suggested_price(window, cx)
                            })),
                    )
                    .into_any_element(),
            ),
            Some(Err(why)) => Some(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(format!("Sem preço sugerido. {why}"))
                    .into_any_element(),
            ),
        };

        let attributes =
            v_flex()
                .gap_1()
                .child(label("Atributos da categoria"))
                .when(draft.attributes.is_empty(), |list| {
                    list.child(
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child("Escolha a categoria para ver os atributos dela."),
                    )
                })
                .child(h_flex().flex_wrap().items_end().gap_2().children(
                    draft.attributes.iter().zip(&editor.attributes).map(
                        |(attribute, (_, input))| {
                            v_flex()
                                .gap_1()
                                .w(scaled(220.))
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .gap_x_1()
                                        .items_center()
                                        // Same height with or without a tag.
                                        .min_h(px(26.))
                                        .child(
                                            div()
                                                .max_w_full()
                                                .text_xs()
                                                .font_medium()
                                                .child(attribute.name.clone()),
                                        )
                                        .children(match attribute.requirement {
                                            Requirement::Required => {
                                                Some(kit::tag("obrigatório", t.danger, cx))
                                            }
                                            Requirement::Recommended => {
                                                Some(kit::tag("recomendado", t.text2, cx))
                                            }
                                            Requirement::Optional => None,
                                        }),
                                )
                                .child(Input::new(input).small())
                        },
                    ),
                ));

        let pictures = v_flex()
            .gap_1()
            .child(label("Fotos da pasta do produto"))
            .child(div().text_xs().text_color(t.text2).child(format!(
                "Marque pelo menos {MIN_PICTURES}, em JPG ou PNG de até 10 MB; a primeira marcada é a capa."
            )))
            .when(editor.folder.is_empty(), |list| {
                list.child(div().text_xs().text_color(t.text2).child(destination::text(
                    "Nenhuma foto na pasta do produto. Arraste fotos para a ficha dele em Produtos.", cx)))
            })
            .children(editor.folder.iter().enumerate().map(|(index, path)| {
                let position = editor.pictures.iter().position(|chosen| chosen == path);
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let text = match position {
                    Some(0) => format!("{name} (capa)"),
                    Some(at) => format!("{name} ({}ª)", at + 1),
                    None => name,
                };
                let this = cx.entity().downgrade();
                let path = path.clone();
                Checkbox::new(("picture", index))
                    .label(text)
                    .checked(position.is_some())
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.toggle_picture(path.clone(), cx));
                    })
            }));

        let checklist = editor
            .validated
            .clone()
            .unwrap_or_else(|| draft.checklist());
        let checklist_card = v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .child(if editor.validated.is_some() {
                        format!("Checklist com o validador {of_channel}")
                    } else {
                        "Checklist (salve para atualizar)".to_owned()
                    }),
            )
            .when(checklist.is_empty(), |list| {
                list.child(
                    div()
                        .text_sm()
                        .text_color(t.success)
                        .child(format!("Nada falta. Valide {on_channel} ou publique.")),
                )
            })
            .children(checklist.iter().map(|item| {
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(kit::tag(
                        if item.blocks { "falta" } else { "aviso" },
                        if item.blocks { t.danger } else { t.text2 },
                        cx,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .child(check_text(&item.check, draft.channel)),
                    )
            }));

        let can_publish = !self.busy && sales_channels::is_connected(cx, draft.channel);
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("publish-draft")
                    .label(format!("Publicar {on_channel}"))
                    .icon(IconName::Upload)
                    .primary()
                    .small()
                    .loading(self.busy)
                    .disabled(!can_publish || is_blocked(&checklist))
                    .on_click(cx.listener(|this, _, window, cx| this.publish(window, cx))),
            )
            .child(
                Button::new("validate-draft")
                    .label(format!("Validar {on_channel}"))
                    .outline()
                    .small()
                    .disabled(!can_publish || draft.category.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.validate(window, cx))),
            )
            .child(
                Button::new("save-draft")
                    .label("Salvar")
                    .outline()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .map(|actions| {
                if !editor.discarding {
                    return actions.child(
                        Button::new("discard-draft")
                            .label("Descartar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.ask_discard(true, cx))),
                    );
                }
                let id = draft.id;
                actions
                    .child(div().text_sm().child("Descartar o rascunho?"))
                    .child(
                        Button::new("confirm-discard-draft")
                            .label("Descartar")
                            .danger()
                            .small()
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.discard(id, window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("keep-draft")
                            .label("Manter")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.ask_discard(false, cx))),
                    )
            })
            .child(
                Button::new("close-draft")
                    .label("Fechar")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let prices = h_flex()
            .gap_2()
            .flex_wrap()
            .child(field("Preço (R$)", 120., &editor.price))
            .when(editor.variations.is_empty(), |prices| {
                prices.child(field("Estoque", 100., &editor.quantity))
            });
        if draft.kind() == DraftKind::CatalogOffer {
            return v_flex()
                .gap_3()
                .pt_3()
                .border_t(t.border_width)
                .border_color(t.frame)
                .child(self.render_catalog(editor, draft, cx))
                .child(condition)
                .child(prices)
                .children(suggestion)
                .child(checklist_card)
                .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
                .child(actions)
                .into_any_element();
        }
        let title_count = match &editor.written {
            Some(written) => format!(
                "{title_length} de {} caracteres",
                written.rules.max_title_chars
            ),
            None => format!("{title_length} caracteres"),
        };
        v_flex()
            .gap_3()
            .pt_3()
            .border_t(t.border_width)
            .border_color(t.frame)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(label("Título"))
                            .child(div().text_xs().text_color(t.text2).child(title_count)),
                    )
                    .child(Input::new(&editor.title).small()),
            )
            .child(self.render_writing(editor, draft, cx))
            .child(category)
            .child(
                h_flex()
                    .gap_4()
                    .flex_wrap()
                    .when(takes_listing_type(draft.channel), |row| {
                        row.child(listing_type)
                    })
                    .child(condition),
            )
            .child(prices.when(takes_listing_type(draft.channel), |prices| {
                prices.child(field("Garantia do vendedor", 180., &editor.warranty))
            }))
            .children(suggestion)
            .when(takes_variations(draft.channel), |form| {
                form.child(self.render_variations(editor, draft, cx))
            })
            .child(attributes)
            .child(pictures)
            .child(
                v_flex()
                    .gap_1()
                    .child(label("Descrição"))
                    .child(Textarea::new(&editor.description).small()),
            )
            .child(checklist_card)
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .child(actions)
            .into_any_element()
    }

    /// The product of the channel's catalog the offer joins, and the search
    /// by GTIN that finds it.
    fn render_catalog(
        &self,
        editor: &Editor,
        draft: &ListingDraft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let kind = draft.channel;
        let chosen = match (catalog_id(draft), &draft.category) {
            (Some(id), Some(category)) => v_flex()
                .gap_0p5()
                .child(div().text_sm().font_medium().child(draft.title.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text2)
                        .child(format!("ASIN {id} · {}", category.name)),
                ),
            _ => v_flex().child(div().text_xs().text_color(t.text2).child(format!(
                "Digite o GTIN (o código de barras da embalagem) e busque o produto {}. Ele já \
                 tem fotos e descrição; você confirma a condição, o preço e o estoque.",
                sales_channels::of_channel(kind)
            ))),
        };
        let connected = sales_channels::is_connected(cx, kind);
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .child(format!("Produto {}", sales_channels::of_channel(kind))),
            )
            .child(chosen)
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .gap_1()
                            .w(scaled(220.))
                            .child(div().text_xs().font_medium().child("GTIN"))
                            .child(Input::new(&editor.gtin).small()),
                    )
                    .child(
                        Button::new("find-catalog-item")
                            .label(format!("Buscar {}", sales_channels::on(kind)))
                            .icon(IconName::Search)
                            .outline()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy || !connected)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.find_catalog_item(window, cx)
                            })),
                    ),
            )
            .children(editor.found.as_ref().map(|items| {
                v_flex()
                    .gap_2()
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let picked = item.clone();
                        let mut facts =
                            vec![format!("ASIN {}", item.id), item.category.name.clone()];
                        if let Some(brand) = &item.brand {
                            facts.insert(0, brand.clone());
                        }
                        h_flex()
                            .gap_3()
                            .items_center()
                            .p_2()
                            .rounded(t.radius_lg)
                            .border(t.border_width)
                            .border_color(t.frame)
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .gap_0p5()
                                    .child(div().text_sm().wrapped().child(item.title.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text2)
                                            .child(facts.join(" · ")),
                                    ),
                            )
                            .child(
                                Button::new(("offer-catalog-item", index))
                                    .label("Oferecer este")
                                    .outline()
                                    .small()
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.offer(picked.clone(), window, cx)
                                    })),
                            )
                    }))
            }))
            .into_any_element()
    }

    /// The Products sold as options of one listing, each with its option
    /// and units, and the picker that adds another.
    fn render_variations(
        &self,
        editor: &Editor,
        draft: &ListingDraft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let heading = |text: &'static str, width: f32| {
            div().w(scaled(width)).text_xs().font_medium().child(text)
        };
        let rows = editor.variations.iter().enumerate().map(|(index, row)| {
            let product = row.product;
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    v_flex()
                        .w(scaled(260.))
                        .min_w_0()
                        .child(div().text_sm().wrapped().child(row.name.clone()))
                        .child(div().text_xs().text_color(t.text2).child(
                            if product == draft.product {
                                format!("{} · produto do rascunho", row.seller_sku)
                            } else {
                                row.seller_sku.clone()
                            },
                        )),
                )
                .child(div().w(scaled(160.)).child(Input::new(&row.option).small()))
                .child(div().w(scaled(90.)).child(Input::new(&row.units).small()))
                .when(product != draft.product, |line| {
                    line.child(
                        Button::new(("remove-variation", index))
                            .label("Tirar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_variation(product, window, cx)
                            })),
                    )
                })
        });
        v_flex()
            .gap_2()
            .child(div().text_xs().font_medium().child("Variações"))
            .child(div().text_xs().text_color(t.text2).child(format!(
                "Opcional. Cada variação é um produto seu, com SKU e estoque próprios, e {} \
                 mostra todas num anúncio só, como cores ou tamanhos.",
                sales_channels::the(draft.channel)
            )))
            .when(!editor.variations.is_empty(), |list| {
                list.child(
                    v_flex()
                        .gap_1()
                        .w(scaled(220.))
                        .child(div().text_xs().font_medium().child("O que muda entre elas"))
                        .child(Input::new(&editor.variation_tier).small()),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(heading("Produto", 260.))
                        .child(heading("Opção", 160.))
                        .child(heading("Estoque", 90.)),
                )
                .children(rows)
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(
                        record_slot().child(
                            record_select(&editor.variation_pick)
                                .search_placeholder("Buscar")
                                .small()
                                .placeholder("Produto da variação"),
                        ),
                    )
                    .child(
                        Button::new("add-variation")
                            .label("Adicionar variação")
                            .icon(IconName::Plus)
                            .outline()
                            .small()
                            .disabled(self.busy || editor.variations.len() >= MAX_VARIATIONS)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_variation(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The button that writes title and description with AI, and what
    /// it needs or what the last text carried.
    fn render_writing(
        &self,
        editor: &Editor,
        draft: &ListingDraft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let off = listing_copy::writing_off(
            &listing_copy::anthropic_state(cx),
            "gerar título e descrição",
        )
        .or_else(|| {
            (draft.channel != SalesChannelKind::MercadoLivre).then(|| {
                format!(
                    "Por enquanto a IA escreve só para o Mercado Livre, com o limite do título \
                         e os termos em alta das categorias dele; {} escreva o título e a \
                         descrição você mesmo.",
                    sales_channels::on(draft.channel)
                )
            })
        })
        .or_else(|| {
            (!sales_channels::is_connected(cx, SalesChannelKind::MercadoLivre)).then(|| {
                "Conecte a conta do Mercado Livre em Configurações › Conexões: o limite do \
                     título e os termos em alta vêm da categoria."
                    .to_owned()
            })
        })
        .or_else(|| {
            draft.category.is_none().then(|| {
                "Escolha a categoria antes de gerar: o limite do título e os termos em alta \
                     vêm dela."
                    .to_owned()
            })
        });
        let hint = match (&off, &editor.written) {
            (Some(off), _) => off.clone(),
            (None, Some(written)) => written_text(written),
            (None, None) => "A IA escreve com o nome do produto, os títulos das ofertas e a ficha \
                             técnica abaixo, e o texto entra nos campos para você revisar."
                .to_owned(),
        };
        v_flex()
            .gap_1()
            .child(
                h_flex().child(
                    Button::new("write-copy")
                        .label(if editor.written.is_some() {
                            "Gerar de novo com IA"
                        } else {
                            "Gerar título e descrição com IA"
                        })
                        .outline()
                        .small()
                        .loading(self.busy)
                        .disabled(self.busy || off.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.write_copy(window, cx))),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(destination::text(hint, cx)),
            )
            .children(editor.writing.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }

    fn set_type(&mut self, listing_type: ListingType, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.listing_type = listing_type;
            editor.validated = None;
        }
        cx.notify();
    }

    fn set_condition(&mut self, condition: Condition, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.condition = condition;
            editor.validated = None;
        }
        cx.notify();
    }
}
