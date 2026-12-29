//! The post being written: its price, picture and text, with everything to
//! read beside it before it goes out.

use std::path::{Path, PathBuf};

use chrono::Utc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, ImageFormat, ObjectFit, Subscription, Window, div, img, px,
};
use mascate_affiliate::{RuleWarning, ShownPrice};
use mascate_kernel::{Currency, Money, RecordId, parse_amount};
use mascate_marketing::{
    ChannelKind, OfferFacts, OfferPost, OfferPrice, POST_PITCH, PostDraft, PostImage, PostProblem,
    PromotionChannel, check_post, post_limits,
};
use mascate_platform::Flag;

use super::gathering::{GivenPrice, Offer, gather};
use super::wording::{INSTAGRAM_CAPTION, pitch_failure, post_failure, problem_text};
use super::{IMAGE_ON_CLIPBOARD, OfferPostsSection, StartPost, offer_posts};
use crate::affiliate::affiliate;
use crate::affiliate_links::{promotion, warning_text};
use crate::appearance::look;
use crate::destination;
use crate::forms::{Outcome, input, notice};
use crate::kit;
use crate::listing_copy::{anthropic_state, listing_copy, writing_off};
use crate::post_destinations;
use crate::post_queue::post_time;
use crate::preferences;
use crate::table::table_row;

/// The picture a post goes with.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Picture {
    None,
    File(PathBuf),
    /// The address typed or the Platform's.
    Url,
}

pub(super) struct Editor {
    /// The saved post, once saved.
    pub(super) post: Option<RecordId>,
    /// `None` when the post's link was deleted: its text still edits.
    pub(super) offer: Option<Offer>,
    pub(super) channel: Option<PromotionChannel>,
    pub(super) facts: OfferFacts,
    pub(super) price: Entity<InputState>,
    pub(super) before: Entity<InputState>,
    /// The price a Platform gave, with when it was seen.
    pub(super) found: Option<OfferPrice>,
    pub(super) picture: Picture,
    pub(super) image_url: Entity<InputState>,
    pub(super) text: Entity<TextareaState>,
    pub(super) restricted: Vec<RuleWarning>,
    pub(super) refused: Option<Flag>,
    pub(super) form: Option<Outcome>,
    /// The last Pitch the AI wrote in the text; held only while the post is
    /// open, so "Gerar texto" keeps it.
    pub(super) pitch: Option<String>,
    /// How the last writing of the Pitch went.
    pub(super) pitching: Option<Outcome>,
    pub(super) _subscriptions: Vec<Subscription>,
}

impl Editor {
    fn draft(&self, cx: &App) -> Option<PostDraft> {
        Some(PostDraft {
            channel: self.channel.as_ref()?.id,
            facts: self.facts.clone(),
            text: self.text.read(cx).value().to_string(),
        })
    }

    /// Everything to read beside the post: what the Marketing finds wrong
    /// for the channel, then what the Program's rules say of the text.
    fn problems(&self, cx: &App) -> (Vec<PostProblem>, Vec<String>) {
        let (Some(draft), Some(channel)) = (self.draft(cx), self.channel.as_ref()) else {
            return (Vec::new(), Vec::new());
        };
        let problems = check_post(&draft, post_limits(channel.kind));
        let mut rules: Vec<String> = Vec::new();
        if let Some(offer) = &self.offer {
            let mut asked = promotion(channel);
            asked.text = draft.text.clone();
            asked.price = self.facts.price.map(|price| ShownPrice {
                typed: self.found != Some(price),
                seen_at: Some(price.seen_at),
            });
            rules.extend(offer.program.rules.check(&asked).iter().map(warning_text));
        }
        rules.extend(self.restricted.iter().map(warning_text));
        (problems, rules)
    }
}

/// An amount the owner typed, in reais; `Err` when it is not one.
pub(super) fn typed_money(text: &str) -> Result<Option<Money>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match parse_amount(text) {
        Some(amount) if !amount.is_sign_negative() => Ok(Some(Money::new(amount, Currency::Brl))),
        _ => Err(()),
    }
}

/// "149,90", as the owner types it.
pub(super) fn money_text(money: Money) -> String {
    money.to_pt_br().trim_start_matches("R$ ").to_owned()
}

/// The picture `editor` has picked, as a post keeps it.
fn picture_of(editor: &Editor, cx: &App) -> Option<PostImage> {
    match &editor.picture {
        Picture::None => None,
        Picture::File(path) => Some(PostImage::File(path.clone())),
        Picture::Url => {
            let url = editor.image_url.read(cx).value().trim().to_owned();
            url.strip_prefix("https://")
                .is_some_and(|rest| !rest.is_empty() && !rest.contains(char::is_whitespace))
                .then_some(PostImage::Url(url))
        }
    }
}

pub(super) fn image_format(path: &Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        _ => None,
    }
}

impl OfferPostsSection {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn editor_for(
        &mut self,
        post: Option<RecordId>,
        offer: Option<Offer>,
        channel: Option<PromotionChannel>,
        facts: OfferFacts,
        found: Option<OfferPrice>,
        picture: Picture,
        image_url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Editor {
        let price = input("149,90", window, cx);
        let before = input("Vazio sem desconto", window, cx);
        let shown = facts.price.or(found);
        if let Some(shown) = shown {
            price.update(cx, |field, cx| {
                field.set_value(money_text(shown.price), window, cx)
            });
            if let Some(was) = shown.before {
                before.update(cx, |field, cx| field.set_value(money_text(was), window, cx));
            }
        }
        let url = input("https://…", window, cx);
        if let Some(image_url) = image_url {
            url.update(cx, |field, cx| field.set_value(image_url, window, cx));
        }
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(8, 24)
                .placeholder("O texto do post")
        });
        let subscriptions = vec![
            cx.subscribe_in(&text, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&url, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.apply_picture(cx);
                }
            }),
        ];
        let mut editor = Editor {
            post,
            offer,
            channel,
            facts,
            price,
            before,
            found,
            picture,
            image_url: url,
            text,
            restricted: Vec::new(),
            refused: None,
            form: None,
            pitch: None,
            pitching: None,
            _subscriptions: subscriptions,
        };
        editor.facts.image = picture_of(&editor, cx);
        editor
    }

    fn pick_picture(&mut self, picture: Picture, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.picture = picture;
        }
        self.apply_picture(cx);
    }

    /// Puts the picked picture in the post's facts: a photo counts against
    /// Telegram's caption, not its text.
    fn apply_picture(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.facts.image = picture_of(editor, cx);
        }
        cx.notify();
    }

    /// Drafts the text again from the price typed and the channel's
    /// template; the price counts as seen now, unless it is the one the
    /// Platform gave.
    pub(super) fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(affiliate), Some(posts)) = (affiliate(cx), offer_posts(cx)) else {
            return;
        };
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let (Some(offer), Some(channel)) = (editor.offer.clone(), editor.channel.clone()) else {
            editor.form = Some(Outcome::Failed(
                "O link ou o canal deste post foi apagado; o texto ainda pode ser editado.".into(),
            ));
            cx.notify();
            return;
        };
        let typed = (
            typed_money(&editor.price.read(cx).value()),
            typed_money(&editor.before.read(cx).value()),
        );
        let price = match typed {
            (Ok(price), Ok(before)) => price.map(|price| {
                let found = editor
                    .found
                    .filter(|found| found.price == price && found.before == before);
                GivenPrice {
                    price: OfferPrice {
                        price,
                        before,
                        seen_at: found.map_or_else(Utc::now, |found| found.seen_at),
                    },
                    typed: found.is_none(),
                }
            }),
            _ => {
                editor.form = Some(Outcome::Failed(
                    "Digite o preço em reais, como 149,90.".into(),
                ));
                cx.notify();
                return;
            }
        };
        let image = picture_of(editor, cx);
        let pitch = editor.pitch.clone();
        editor.form = None;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            gather(
                &affiliate,
                &posts,
                &offer,
                &channel,
                price,
                image,
                pitch.as_deref(),
            )
            .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let gathered = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let Some(editor) = this.editor.as_mut() else {
                    return;
                };
                match gathered {
                    Ok(gathered) => {
                        editor.text.update(cx, |field, cx| {
                            field.set_value(gathered.draft.text.clone(), window, cx)
                        });
                        editor.facts = gathered.draft.facts;
                        editor.restricted = gathered.restricted;
                        editor.refused = gathered.refused;
                    }
                    Err(error) => editor.form = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Writes the Pitch with AI and puts it in the text, in place of the
    /// last one; the text stays editable and nothing is saved.
    fn write_pitch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(posts), Some((_, writer))) = (offer_posts(cx), listing_copy(cx)) else {
            return;
        };
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let Some(draft) = editor.draft(cx) else {
            editor.pitching = Some(Outcome::Failed(
                "O canal deste post foi apagado em Divulgação.".into(),
            ));
            cx.notify();
            return;
        };
        let previous = editor.pitch.clone();
        editor.pitching = None;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            posts
                .write_pitch(writer.as_ref(), &draft, previous.as_deref())
                .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let written = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let Some(editor) = this.editor.as_mut() else {
                    return;
                };
                match written {
                    Ok(pitched) => {
                        editor.text.update(cx, |field, cx| {
                            field.set_value(pitched.draft.text.clone(), window, cx)
                        });
                        editor.pitching = Some(Outcome::Done(
                            if pitched.edits_replaced {
                                "Chamada escrita. O texto foi gerado de novo pelo modelo do canal \
                                 com ela, e o que você tinha mudado à mão saiu. Confira antes de \
                                 salvar."
                            } else {
                                "Chamada escrita no texto. Confira e edite antes de salvar."
                            }
                            .into(),
                        ));
                        editor.pitch = Some(pitched.pitch);
                    }
                    Err(error) => {
                        editor.pitching = Some(Outcome::Failed(pitch_failure(&error).into()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Saves the post, then hands `done` the saved post.
    pub(super) fn save_then<D>(&mut self, window: &mut Window, cx: &mut Context<Self>, done: D)
    where
        D: FnOnce(&mut Self, OfferPost, &mut Window, &mut Context<Self>) + 'static,
    {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let Some(draft) = editor.draft(cx) else {
            editor.form = Some(Outcome::Failed(
                "O canal deste post foi apagado em Divulgação.".into(),
            ));
            cx.notify();
            return;
        };
        if matches!(editor.picture, Picture::Url) && editor.facts.image.is_none() {
            editor.form = Some(Outcome::Failed(
                "O link da imagem começa com https://.".into(),
            ));
            cx.notify();
            return;
        }
        let saved = editor.post;
        editor.form = None;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            match saved {
                Some(id) => posts.update(id, &draft).await,
                None => posts.create(&draft).await,
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let saved = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match saved {
                    Ok(post) => {
                        if let Some(editor) = this.editor.as_mut() {
                            editor.post = Some(post.id);
                        }
                        done(this, post, window, cx);
                        this.refresh(window, cx);
                    }
                    Err(error) => {
                        if let Some(editor) = this.editor.as_mut() {
                            editor.form = Some(Outcome::Failed(post_failure(&error).into()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(window, cx, |this, _, _, _| {
            if let Some(editor) = this.editor.as_mut() {
                editor.form = Some(Outcome::Done("Rascunho salvo.".into()));
            }
        });
    }

    pub(super) fn render_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let context = preferences::work_context(cx);
        let rows: Vec<AnyElement> = self
            .links
            .iter()
            .filter(|link| context.shows_platform(link.program.platform))
            .enumerate()
            .map(|(index, link)| {
                let start = StartPost {
                    link: link.id,
                    platform: link.program.platform,
                    found: None,
                    image: None,
                };
                table_row(&t)
                    .child(kit::tag(link.program.platform.name(), t.text2, cx))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} · {}",
                        link.product,
                        self.channel_name(link.channel)
                    )))
                    .child(
                        Button::new(("start-post", index))
                            .label("Criar post")
                            .primary()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start(&start, window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.border)
            .bg(t.raised)
            .child(div().font_medium().child("De qual link é o post?"))
            .when(rows.is_empty(), |picker| {
                picker.child(div().text_sm().text_color(t.text2).child(destination::text(
                    "Nenhum link de afiliado ainda: crie um em Afiliação › Links de afiliado ou em \
                     Ofertas › Buscar na Shopee.",
                    cx,
                )))
            })
            .children(rows)
            .child(
                h_flex().child(
                    Button::new("close-post-picker")
                        .label("Fechar")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.picking = false;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    /// The button that writes the Pitch with AI, what it needs, and how the
    /// last writing went.
    fn render_pitch(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let off = writing_off(&anthropic_state(cx), "escrever a chamada");
        let hint = off.clone().unwrap_or_else(|| {
            format!(
                "A IA escreve só a frase de {POST_PITCH}, com o nome do produto, o programa e o \
                 canal; preço, desconto, link e \"#publi\" continuam vindo do app."
            )
        });
        v_flex()
            .gap_1()
            .child(
                h_flex().child(
                    Button::new("write-pitch")
                        .label(if editor.pitch.is_some() {
                            "Escrever outra chamada com IA"
                        } else {
                            "Escrever chamada com IA"
                        })
                        .outline()
                        .small()
                        .loading(self.busy)
                        .disabled(self.busy || off.is_some() || editor.channel.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.write_pitch(window, cx))),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(destination::text(hint, cx)),
            )
            .children(editor.pitching.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }

    pub(super) fn render_editor(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let (problems, rules) = editor.problems(cx);
        let blocked = problems.iter().any(PostProblem::blocks);
        let unpublishable = problems.iter().any(PostProblem::blocks_publishing);
        let kind = editor.channel.as_ref().map(|channel| channel.kind);
        let publishes = kind.is_some_and(post_destinations::publishes);
        let channel = editor.channel.as_ref().map_or_else(
            || "canal apagado".to_owned(),
            |channel| channel.name.clone(),
        );
        let queued = self
            .posts
            .iter()
            .find(|post| Some(post.id) == editor.post && post.status.queued())
            .map(|post| {
                format!(
                    "Este post está na fila para {}. Salvar uma mudança tira ele da fila até você \
                     agendar de novo.",
                    post.scheduled_at.map(post_time).unwrap_or_default()
                )
            });
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(div().w(px(160.)).child(Input::new(input).small()))
        };
        let photos = editor
            .offer
            .as_ref()
            .map(|offer| offer.photos.clone())
            .unwrap_or_default();
        let mut pictures: Vec<(String, Picture)> = vec![("Sem foto".into(), Picture::None)];
        pictures.extend(photos.into_iter().map(|path| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            (name, Picture::File(path))
        }));
        pictures.push(("Link da imagem".into(), Picture::Url));
        let chips = pictures
            .into_iter()
            .enumerate()
            .map(|(index, (label, picture))| {
                let chip = Button::new(("post-picture", index)).label(label).small();
                if picture == editor.picture {
                    chip.primary()
                } else {
                    chip.ghost()
                }
                .on_click(cx.listener(move |this, _, _, cx| this.pick_picture(picture.clone(), cx)))
            });
        let price_note = match (&editor.refused, editor.facts.price_needs_time) {
            (Some(flag), _) => Some(flag.reason.to_owned()),
            (None, true) => Some(
                "Este programa pede a data e a hora do preço: o app põe a hora de quando você \
                 gera o texto, em horário de Brasília, e o aviso da política."
                    .to_owned(),
            ),
            (None, false) => None,
        };
        let image_action: Option<AnyElement> = match &editor.facts.image {
            Some(PostImage::File(path)) if IMAGE_ON_CLIPBOARD => {
                let path = path.clone();
                Some(
                    Button::new("copy-post-image")
                        .label("Copiar imagem")
                        .outline()
                        .small()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.copy_image(path.clone(), cx)),
                        )
                        .into_any_element(),
                )
            }
            Some(PostImage::File(path)) => {
                let path = path.clone();
                Some(
                    Button::new("open-post-folder")
                        .label("Abrir pasta")
                        .tooltip("Arraste a foto da pasta para o post.")
                        .outline()
                        .small()
                        .on_click(move |_, _, cx| cx.reveal_path(&path))
                        .into_any_element(),
                )
            }
            Some(PostImage::Url(url)) => {
                let url = url.clone();
                Some(
                    Button::new("open-post-image")
                        .label("Abrir imagem")
                        .outline()
                        .small()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element(),
                )
            }
            None => None,
        };
        let text = editor.text.read(cx).value().to_string();
        let preview = v_flex()
            .gap_2()
            .w(px(360.))
            .flex_none()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.border)
            .bg(t.surface)
            .child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(format!("Prévia · {channel}")),
            )
            .children(match &editor.facts.image {
                Some(PostImage::File(path)) => Some(
                    img(path.clone())
                        .w_full()
                        .h(px(200.))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                ),
                Some(PostImage::Url(url)) => Some(
                    div()
                        .text_xs()
                        .text_color(t.text2)
                        .truncate()
                        .child(format!("Imagem da plataforma: {url}"))
                        .into_any_element(),
                ),
                None => None,
            })
            .child(div().text_sm().child(destination::text(text, cx)));
        let editing = v_flex()
            .flex_1()
            .min_w(px(360.))
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .flex_wrap()
                    .child(field("Preço (R$)", &editor.price))
                    .child(field("De (R$)", &editor.before))
                    .child(
                        Button::new("generate-post")
                            .label("Gerar texto")
                            .outline()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy || editor.offer.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx))),
                    ),
            )
            .children(price_note.map(|note| div().text_xs().text_color(t.text2).child(note)))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child("Imagem"))
                    .child(h_flex().flex_wrap().gap_1().children(chips))
                    .when(editor.picture == Picture::Url, |images| {
                        images.child(
                            div()
                                .w(px(420.))
                                .child(Input::new(&editor.image_url).small()),
                        )
                    }),
            )
            .child(self.render_pitch(editor, cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child("Texto"))
                    .child(Textarea::new(&editor.text).small()),
            )
            .when(!problems.is_empty() || !rules.is_empty(), |editing| {
                editing.child(
                    v_flex()
                        .gap_1()
                        .children(problems.iter().map(|problem| {
                            let text = problem_text(problem);
                            if problem.blocks_publishing() {
                                kit::error_notice(text, cx).into_any_element()
                            } else {
                                kit::info_notice(text, cx).into_any_element()
                            }
                        }))
                        .children(
                            rules
                                .into_iter()
                                .map(|rule| kit::info_notice(rule, cx).into_any_element()),
                        ),
                )
            })
            .children(queued.map(|text| kit::info_notice(text, cx)))
            .when(kind == Some(ChannelKind::Instagram), |editor| {
                editor.child(kit::info_notice(INSTAGRAM_CAPTION, cx))
            })
            .children(editor.form.as_ref().map(|outcome| notice(outcome, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .children(publishes.then(|| {
                        Button::new("publish-post-now")
                            .label("Publicar agora")
                            .primary()
                            .small()
                            .disabled(self.busy || unpublishable || self.confirming.is_some())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_editing(false, window, cx)
                            }))
                    }))
                    .children(publishes.then(|| {
                        Button::new("schedule-post-editing")
                            .label("Agendar")
                            .outline()
                            .small()
                            .disabled(self.busy || blocked || self.confirming.is_some())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_editing(true, window, cx)
                            }))
                    }))
                    .child({
                        let copy = Button::new("copy-post-text")
                            .label("Copiar texto")
                            .small()
                            .disabled(self.busy || blocked)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.copy_editing(window, cx)),
                            );
                        if publishes {
                            copy.outline()
                        } else {
                            copy.primary()
                        }
                    })
                    .children(image_action)
                    .child(
                        Button::new("save-post")
                            .label("Salvar rascunho")
                            .outline()
                            .small()
                            .disabled(self.busy || blocked)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("close-post")
                            .label("Fechar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editor = None;
                                cx.notify();
                            })),
                    ),
            );
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.raised)
            .child(div().font_medium().child(format!(
                "{} · {} · {channel}",
                if editor.post.is_some() {
                    "Post"
                } else {
                    "Novo post"
                },
                editor.facts.product
            )))
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .flex_wrap()
                    .child(editing)
                    .child(preview),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_amounts_read_as_reais() {
        assert_eq!(
            typed_money("149,90"),
            Ok(Some(Money::new(
                rust_decimal::Decimal::new(14990, 2),
                Currency::Brl
            )))
        );
        assert_eq!(typed_money("  "), Ok(None));
        assert_eq!(typed_money("caro"), Err(()));
        assert_eq!(typed_money("-3"), Err(()));
        assert_eq!(
            money_text(Money::new(
                rust_decimal::Decimal::new(129990, 2),
                Currency::Brl
            )),
            "1.299,90"
        );
    }
}
