//! Posts de oferta on Divulgação (#102): an Offer Post from an Affiliate
//! Link, its text born from the channel's template, edited with a preview
//! and the problems beside it, then copied with a click. The app gathers
//! the facts the Marketing drafts from (ADR 0031, decision 5): the link and
//! its Program's rules from the Affiliate, the Product's name and photos
//! from the Catalog, the price typed or the one Shopee's search gave. An
//! Amazon price waits for its Restricted Feature; without it the post goes
//! without a price. A post on a Telegram channel also goes out through the
//! bot (#103), and one on a Pinterest channel as a Pin on its board (#155),
//! after the owner reads the final text, picture and channel and confirms;
//! one that may have gone out waits for the owner to look.
//! Confirmed for a time instead, it waits in the queue (#104, and on every
//! destination since #157), listed with what is late, unconfirmed, failed
//! or published today and with any destination at its limit.
//! Scheduling offers the dates of the coming Sales Events (#105).
//! "Escrever chamada com IA" writes the post's Pitch with the Claude API
//! (#182), in the template's `{chamada}` line. Focused on one product's
//! links, the section is the Passo a passo's Divulgar step (#198).

mod editor;
mod gathering;
mod publishing;
mod wording;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, Global, Image, Subscription, Window, div, px,
};
use mascate_affiliate::{AffiliateLink, AffiliatePlatform};
use mascate_kernel::RecordId;
use mascate_marketing::{
    ChannelKind, LATE_AFTER_MINUTES, OfferFacts, OfferPost, OfferPosts, OfferPrice,
    PRICE_KEEPS_HOURS, PostError, PostImage, PostQueue, PostStatus, PromotionChannel,
};

use crate::affiliate::{affiliate, failure};
use crate::appearance::look;
use crate::catalog::{self, day_and_time};
use crate::failures;
use crate::forms::{Outcome, input, notice};
use crate::kit;
use crate::long_list::LongList;
use crate::post_destinations;
use crate::post_queue::post_time;
use crate::preferences;
use crate::promotion_channels::{ChannelChanges, promotion_channels};
use crate::table::table_row;
use crate::work_context::{self, WorkContext};

use editor::{Editor, Picture, image_format};
use gathering::{forbidden_contacts, read_offer, short_link_for};
use publishing::Confirming;
use wording::{limit_text, named_platform};
pub(crate) use wording::{post_failure, template_variables};

/// The app's Offer Posts; absent when the database did not open.
pub struct AppOfferPosts(pub Arc<OfferPosts>);

impl Global for AppOfferPosts {}

pub(crate) fn offer_posts(cx: &App) -> Option<Arc<OfferPosts>> {
    cx.try_global::<AppOfferPosts>().map(|app| app.0.clone())
}

/// Counts the changes to the posts, copies and the queue's turns
/// included, so the disclosure Reminder and the lists are read again.
#[derive(Default)]
pub struct PostChanges(pub u64);

impl Global for PostChanges {}

/// Asks Divulgação to start a post from an Affiliate Link.
pub struct StartPost {
    pub link: RecordId,
    /// The link's Platform, which the Work Context has to show.
    pub platform: AffiliatePlatform,
    /// The price a Platform gave, as Shopee's search does.
    pub found: Option<OfferPrice>,
    /// The Platform's picture of the product.
    pub image: Option<String>,
}

/// GPUI hands an image on the clipboard to other apps on Windows and
/// macOS; on Linux, X11 and Wayland alike, it offers them only text, so
/// the photo opens in its folder instead.
const IMAGE_ON_CLIPBOARD: bool = cfg!(any(target_os = "windows", target_os = "macos"));

pub struct OfferPostsSection {
    posts: Vec<OfferPost>,
    queue: PostQueue,
    links: Vec<AffiliateLink>,
    channels: Vec<PromotionChannel>,
    /// "Novo post" lists the links to start from.
    picking: bool,
    editor: Option<Editor>,
    /// The post asking to confirm its deletion.
    deleting: Option<RecordId>,
    /// The post waiting for the owner to confirm it goes out.
    confirming: Option<Confirming>,
    /// The day and time typed to schedule a post.
    when: Entity<InputState>,
    busy: bool,
    list: LongList,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    outcome: Option<Outcome>,
    /// Set on the Passo a passo's section: the Affiliate Links whose posts
    /// it shows, with no queue and no picker.
    focused: Option<Vec<RecordId>>,
    _subscriptions: Vec<Subscription>,
}

impl OfferPostsSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_global_in::<ChannelChanges>(window, Self::refresh),
            cx.observe_global_in::<PostChanges>(window, Self::refresh),
        ];
        let mut section = Self {
            posts: Vec::new(),
            queue: PostQueue::default(),
            links: Vec::new(),
            channels: Vec::new(),
            picking: false,
            editor: None,
            deleting: None,
            confirming: None,
            when: input("16/10 19:30", window, cx),
            busy: false,
            list: LongList::new("offer-posts"),
            reads: 0,
            loaded: false,
            outcome: None,
            focused: None,
            _subscriptions: subscriptions,
        };
        section.refresh(window, cx);
        section
    }

    /// The section as a step of the Passo a passo: the editor, the
    /// confirmation and the posts of the links it focuses on.
    pub fn focused(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut section = Self::new(window, cx);
        section.focused = Some(Vec::new());
        section
    }

    /// Focuses a focused section on the posts of `links`; the editor and a
    /// confirmation of another link's post close without sending anything.
    pub fn focus(&mut self, links: Vec<RecordId>, cx: &mut Context<Self>) {
        let editing = |link: RecordId| links.contains(&link);
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| !editing(editor.facts.link_id))
        {
            self.editor = None;
        }
        if self.focused.as_ref() != Some(&links) {
            self.confirming = None;
        }
        self.focused = Some(links);
        cx.notify();
    }

    /// Reads the posts, the links and the channels again.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(posts), Some(affiliate), Some(channels)) =
            (offer_posts(cx), affiliate(cx), promotion_channels(cx))
        else {
            return;
        };
        self.reads += 1;
        let read = self.reads;
        let working = cx.background_executor().spawn(async move {
            let posts = async { Ok((posts.posts().await?, posts.queue().await?)) }
                .await
                .map_err(|error: PostError| post_failure(&error));
            let links = affiliate.links().await.map_err(|error| failure(&error));
            let channels = channels.channels().await.map_err(|error| {
                failures::technical("Não consegui ler os canais de divulgação", &error)
            });
            (posts, links, channels)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (posts, links, channels) = working.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads != read {
                    return;
                }
                this.loaded = true;
                let read = (|| Ok::<_, String>((posts?, links?, channels?)))();
                match read {
                    Ok(((posts, queue), links, channels)) => {
                        this.posts = posts;
                        this.queue = queue;
                        this.links = links;
                        this.channels = channels;
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                if let Some(editor) = this.editor.as_mut()
                    && let Some(channel) = &editor.channel
                {
                    editor.channel = this.channels.iter().find(|c| c.id == channel.id).cloned();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The affiliate Platform of `post`: its link's Program's, or the one it
    /// names when the link is gone.
    fn platform_of(&self, post: &OfferPost) -> Option<AffiliatePlatform> {
        let facts = &post.draft.facts;
        self.links
            .iter()
            .find(|link| link.id == facts.link_id)
            .map(|link| link.program.platform)
            .or_else(|| named_platform(&facts.platform))
    }

    /// Whether `post` shows in the Work Context.
    fn shown(&self, post: &OfferPost, cx: &App) -> bool {
        let context = preferences::work_context(cx);
        self.platform_of(post)
            .map_or(context == WorkContext::All, |platform| {
                context.shows_platform(platform)
            })
    }

    /// Follows a new Work Context: the editor and a confirmation of a post
    /// of a Platform it does not show close without sending anything; the
    /// saved posts and the queue stay as they were.
    pub fn follow_context(&mut self, cx: &mut Context<Self>) {
        let context = preferences::work_context(cx);
        work_context::close_outside_platform(&mut self.editor, context, |editor| {
            editor
                .offer
                .as_ref()
                .map(|offer| offer.program.platform)
                .or_else(|| named_platform(&editor.facts.platform))
        });
        work_context::close_outside_platform(&mut self.confirming, context, |confirming| {
            named_platform(&confirming.platform)
        });
        self.deleting = None;
        cx.notify();
    }

    fn channel_name(&self, id: RecordId) -> String {
        self.channels
            .iter()
            .find(|channel| channel.id == id)
            .map_or_else(
                || "canal apagado".to_owned(),
                |channel| channel.name.clone(),
            )
    }

    /// Opens the editor on a new post from the link `start` names, with the
    /// price and picture it brings.
    pub fn start(&mut self, start: &StartPost, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = false;
        self.outcome = None;
        let (Some(affiliate), Some(channels)) = (affiliate(cx), promotion_channels(cx)) else {
            return;
        };
        let catalog = catalog::catalog(cx);
        let (link, found, image) = (start.link, start.found, start.image.clone());
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            let links = affiliate.links().await.map_err(|error| failure(&error))?;
            let link = links
                .into_iter()
                .find(|known| known.id == link)
                .ok_or_else(|| "Esse link de afiliado foi apagado.".to_owned())?;
            let channel = channels.channel(link.channel).await.map_err(|_| {
                "O canal deste link foi apagado em Divulgação: crie o link de novo num canal."
                    .to_owned()
            })?;
            let offer = read_offer(&affiliate, catalog.as_deref(), link)
                .await
                .map_err(|error| failure(&error))?;
            Ok::<_, String>((offer, channel))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match read {
                    Ok((offer, channel)) => {
                        let picture = if image.is_some() {
                            Picture::Url
                        } else {
                            offer
                                .photos
                                .first()
                                .cloned()
                                .map_or(Picture::None, Picture::File)
                        };
                        let facts = OfferFacts {
                            link_id: offer.link.id,
                            link: short_link_for(&offer.link, &channel)
                                .unwrap_or_else(|| offer.link.tagged.clone()),
                            product: offer.product.clone(),
                            platform: offer.program.platform.name().to_owned(),
                            price: None,
                            image: None,
                            price_needs_time: offer.program.rules.price_needs_time,
                            forbidden_contacts: forbidden_contacts(&offer.program.rules),
                        };
                        let editor = this.editor_for(
                            None,
                            Some(offer),
                            Some(channel),
                            facts,
                            found,
                            picture,
                            image,
                            window,
                            cx,
                        );
                        this.editor = Some(editor);
                        this.generate(window, cx);
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens a saved post in the editor, with its offer when the link is
    /// still there.
    fn open(&mut self, post: OfferPost, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = false;
        self.outcome = None;
        let Some(affiliate) = affiliate(cx) else {
            return;
        };
        let catalog = catalog::catalog(cx);
        let link = self
            .links
            .iter()
            .find(|link| link.id == post.draft.facts.link_id)
            .cloned();
        let channel = self
            .channels
            .iter()
            .find(|channel| channel.id == post.draft.channel)
            .cloned();
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            match link {
                Some(link) => read_offer(&affiliate, catalog.as_deref(), link).await.ok(),
                None => None,
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let offer = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let facts = post.draft.facts.clone();
                let (picture, url) = match &facts.image {
                    Some(PostImage::File(path)) => (Picture::File(path.clone()), None),
                    Some(PostImage::Url(url)) => (Picture::Url, Some(url.clone())),
                    None => (Picture::None, None),
                };
                let editor = this.editor_for(
                    Some(post.id),
                    offer,
                    channel,
                    facts,
                    None,
                    picture,
                    url,
                    window,
                    cx,
                );
                editor.text.update(cx, |field, cx| {
                    field.set_value(post.draft.text.clone(), window, cx)
                });
                this.editor = Some(editor);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Saves the editor's post, then copies its text.
    fn copy_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(window, cx, |this, post, window, cx| {
            this.copy_text(post, window, cx)
        });
    }

    /// Copies the post's text and notes it went out.
    fn copy_text(&mut self, post: OfferPost, window: &mut Window, cx: &mut Context<Self>) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(post.draft.text.clone()));
        let message = format!(
            "Texto do post de {} copiado: cole no {}.",
            post.draft.facts.product,
            self.channel_name(post.draft.channel)
        );
        match self
            .editor
            .as_mut()
            .filter(|editor| editor.post == Some(post.id))
        {
            Some(editor) => editor.form = Some(Outcome::Done(message.into())),
            None => self.outcome = Some(Outcome::Done(message.into())),
        }
        let id = post.id;
        let working = cx
            .background_executor()
            .spawn(async move { posts.copied(id).await });
        cx.spawn_in(window, async move |this, cx| {
            let copied = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = copied {
                    this.outcome = Some(Outcome::Failed(post_failure(&error).into()));
                }
                cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Puts the photo on the clipboard, read off the UI thread.
    fn copy_image(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(format) = image_format(&path) else {
            return;
        };
        let reading = cx
            .background_executor()
            .spawn(async move { std::fs::read(&path) });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                let outcome = match read {
                    Ok(bytes) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                            format, bytes,
                        )));
                        Outcome::Done("Foto copiada: cole junto com o texto.".into())
                    }
                    Err(error) => Outcome::Failed(
                        failures::technical("Não consegui ler a foto", &error).into(),
                    ),
                };
                if let Some(editor) = this.editor.as_mut() {
                    editor.form = Some(outcome);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        self.deleting = None;
        let working = cx
            .background_executor()
            .spawn(async move { posts.delete(id).await });
        cx.spawn_in(window, async move |this, cx| {
            let deleted = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.outcome = Some(match deleted {
                    Ok(()) => Outcome::Done("Post apagado.".into()),
                    Err(error) => Outcome::Failed(post_failure(&error).into()),
                });
                if this
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.post == Some(id))
                {
                    this.editor = None;
                }
                this.refresh(window, cx);
            });
        })
        .detach();
    }

    fn render_post(&self, index: usize, post: &OfferPost, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let facts = &post.draft.facts;
        let copied = match post.copied_at {
            Some(at) => format!("copiado em {}", day_and_time(at)),
            None => "ainda não copiado".to_owned(),
        };
        let when = post.scheduled_at.map(post_time).unwrap_or_default();
        let status = match (post.status, &post.sent) {
            (PostStatus::Draft, _) => "rascunho".to_owned(),
            (PostStatus::Scheduled, _) => format!("agendado para {when}"),
            (PostStatus::Late, _) => format!("atrasado: era para {when}"),
            (PostStatus::PriceExpired, _) => format!("preço vencido: era para {when}"),
            (PostStatus::Sending, _) => "publicando…".to_owned(),
            (PostStatus::Sent, Some(sent)) => format!("publicado em {}", day_and_time(sent.at)),
            (PostStatus::Sent, None) => "publicado".to_owned(),
            (PostStatus::Unconfirmed, _) => "não confirmado".to_owned(),
            (PostStatus::Failed, _) => "não publicado".to_owned(),
        };
        let kind = self.kind_of(post.draft.channel);
        let publishes = kind.is_some_and(post_destinations::publishes);
        let (opened, copying, id) = (post.clone(), post.clone(), post.id);
        let again = matches!(post.status, PostStatus::Failed | PostStatus::Unconfirmed);
        let publish = (publishes && post.status.publishable()).then(|| {
            Button::new(("publish-post", index))
                .label(if again {
                    "Publicar de novo"
                } else {
                    "Publicar agora"
                })
                .outline()
                .small()
                .disabled(self.busy || self.confirming.is_some())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.prepare(id, false, window, cx)),
                )
        });
        let schedule =
            (publishes && post.status.publishable() && post.status != PostStatus::Unconfirmed)
                .then(|| {
                    Button::new(("schedule-post", index))
                        .label(if post.status.queued() {
                            "Reagendar"
                        } else {
                            "Agendar"
                        })
                        .outline()
                        .small()
                        .disabled(self.busy || self.confirming.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.prepare(id, true, window, cx)
                        }))
                });
        let unschedule = post.status.queued().then(|| {
            Button::new(("unschedule-post", index))
                .label("Tirar da fila")
                .ghost()
                .small()
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| this.unschedule(id, window, cx)))
        });
        let waiting = match post.status {
            PostStatus::Late => Some(format!(
                "A hora passou de {LATE_AFTER_MINUTES} minutos sem o post sair (app fechado, \
                 publicação pausada, conexão fora do ar ou limite do destino), e oferta e preço \
                 podem ter mudado: publique agora ou reagende."
            )),
            PostStatus::PriceExpired => Some(format!(
                "O preço foi visto há mais de {PRICE_KEEPS_HOURS} horas, mais do que {} deixa \
                 guardar: abra o post, digite o preço de agora, gere o texto e agende de novo.",
                facts.platform
            )),
            _ => None,
        };
        let check = kind
            .filter(|&kind| {
                post.status == PostStatus::Unconfirmed && post_destinations::checks_fate(kind)
            })
            .map(|kind| {
                let name = post_destinations::destination_name(kind).unwrap_or("canal");
                Button::new(("check-post-fate", index))
                    .label(format!("Conferir no {name}"))
                    .primary()
                    .small()
                    .disabled(self.busy)
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.check_fate(id, kind, window, cx)
                        }),
                    )
            });
        let mark = (post.status == PostStatus::Unconfirmed).then(|| {
            Button::new(("mark-post-published", index))
                .label("Marcar como publicado")
                .outline()
                .small()
                .disabled(self.busy)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.mark_published(id, window, cx)),
                )
        });
        let open_sent = post
            .sent
            .as_ref()
            .and_then(|sent| sent.link.clone())
            .map(|link| {
                let name = kind
                    .and_then(post_destinations::destination_name)
                    .unwrap_or("canal");
                kit::external_link(
                    format!("open-sent-post-{index}"),
                    format!("Abrir no {name}"),
                    link,
                    cx,
                )
            });
        let failure = post
            .failure
            .as_ref()
            .filter(|_| matches!(post.status, PostStatus::Failed | PostStatus::Unconfirmed))
            .map(|failure| {
                let text = post_destinations::publish_failure(
                    kind.unwrap_or(ChannelKind::TelegramChannel),
                    failure,
                );
                if failure.may_have_gone_out() {
                    kit::info_notice(text, cx)
                } else {
                    kit::error_notice(text, cx)
                }
            });
        let actions = if self.deleting == Some(id) {
            h_flex()
                .gap_2()
                .items_center()
                .child(div().text_xs().child("Apagar o post?"))
                .child(
                    Button::new(("confirm-delete-post", index))
                        .label("Apagar")
                        .danger()
                        .small()
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.delete(id, window, cx)),
                        ),
                )
                .child(
                    Button::new(("keep-post", index))
                        .label("Manter")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.deleting = None;
                            cx.notify();
                        })),
                )
        } else {
            h_flex()
                .gap_2()
                .flex_wrap()
                .children(open_sent)
                .children(check)
                .children(mark)
                .children(publish)
                .children(schedule)
                .when(post.status.editable(), |actions| {
                    actions.child(
                        Button::new(("open-post", index))
                            .label("Abrir")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open(opened.clone(), window, cx)
                            })),
                    )
                })
                .child(
                    Button::new(("copy-post", index))
                        .label("Copiar texto")
                        .outline()
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.copy_text(copying.clone(), window, cx)
                        })),
                )
                .children(unschedule)
                .child(
                    Button::new(("delete-post", index))
                        .label("Apagar")
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.deleting = Some(id);
                            cx.notify();
                        })),
                )
        };
        table_row(&t)
            .flex_wrap()
            .child(kit::tag(facts.platform.clone(), t.text2, cx))
            .children(kind.map(|kind| kit::tag(kind.name(), t.text2, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(240.))
                    .child(div().font_medium().truncate().child(format!(
                        "{} · {}",
                        facts.product,
                        self.channel_name(post.draft.channel)
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child(format!("{status} · {copied}")),
                    ),
            )
            .child(actions)
            .children(failure.map(|notice| div().w_full().child(notice)))
            .children(waiting.map(|text| div().w_full().child(kit::info_notice(text, cx))))
            .into_any_element()
    }
}

impl Render for OfferPostsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let editor = self.editor.take();
        let editing = editor.as_ref().map(|editor| self.render_editor(editor, cx));
        self.editor = editor;
        let confirming = self.confirming.take();
        let confirmation = confirming
            .as_ref()
            .map(|confirming| self.render_confirmation(confirming, cx));
        self.confirming = confirming;
        if let Some(links) = &self.focused {
            let rows: Vec<AnyElement> = self
                .posts
                .iter()
                .filter(|post| links.contains(&post.draft.facts.link_id))
                .enumerate()
                .map(|(index, post)| self.render_post(index, post, cx))
                .collect();
            return v_flex()
                .gap_3()
                .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
                .children(confirmation)
                .children(editing)
                .children(rows);
        }
        let queue = self.queue.clone();
        let mut index = 0;
        let mut groups: Vec<AnyElement> = Vec::new();
        for (title, posts) in [
            ("Esperando você", &queue.waiting),
            ("Agendados", &queue.scheduled),
            ("Não confirmados", &queue.unconfirmed),
            ("Com falha", &queue.failed),
            ("Publicados hoje", &queue.published_today),
        ] {
            let posts: Vec<&OfferPost> = posts.iter().filter(|post| self.shown(post, cx)).collect();
            if posts.is_empty() {
                continue;
            }
            groups.push(
                div()
                    .text_sm()
                    .font_medium()
                    .child(format!("{title} ({})", posts.len()))
                    .into_any_element(),
            );
            for post in posts {
                groups.push(self.render_post(index, post, cx));
                index += 1;
            }
        }
        let unqueued: Vec<usize> = (0..self.posts.len())
            .filter(|at| {
                let post = &self.posts[*at];
                !queue.holds(post.id) && self.shown(post, cx)
            })
            .collect();
        let ids: Vec<RecordId> = unqueued.iter().map(|at| self.posts[*at].id).collect();
        let none = ids.is_empty();
        let rows = self.list.rows(ids, px(12.), cx, move |this, row, cx| {
            this.render_post(row, &this.posts[unqueued[row]], cx)
        });
        // A deleted channel's posts still show where they stand.
        let queues = !groups.is_empty()
            || self
                .channels
                .iter()
                .any(|channel| channel.kind.has_destination());
        let paused = queue.paused;
        let queue_block = queues.then(|| {
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .items_center()
                        .child(kit::section_heading("Fila de publicação"))
                        .child(if paused {
                            kit::tag("publicação pausada", t.text2, cx)
                        } else {
                            kit::tag("publicação ligada", t.accent_text, cx)
                        })
                        .child(
                            Button::new("pause-queue")
                                .label(if paused {
                                    "Retomar publicação"
                                } else {
                                    "Pausar publicação"
                                })
                                .outline()
                                .small()
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_paused(!paused, window, cx)
                                })),
                        ),
                )
                .child(div().text_sm().text_color(t.text2).child(format!(
                    "Um post agendado sai sozinho na hora pelo Telegram, Instagram ou Pinterest, \
                     com o app aberto ou na bandeja, um por vez e com alguns segundos entre dois \
                     posts do mesmo chat ou da mesma conta. O Instagram e o Pinterest têm limite \
                     de posts por dia: no limite, o post espera na fila. Se a hora passar de \
                     {LATE_AFTER_MINUTES} minutos sem ele sair, ele espera você. Pausada, a fila \
                     não publica nada."
                )))
                .children(
                    queue
                        .limited
                        .iter()
                        .map(|limit| kit::info_notice(limit_text(limit), cx)),
                )
                .when(self.loaded && groups.is_empty(), |block| {
                    block.child(div().text_sm().text_color(t.text2).child(
                        "Nada na fila: use Agendar num post de canal do Telegram, do Instagram ou \
                         do Pinterest.",
                    ))
                })
                .children(groups)
        });
        v_flex()
            .gap_3()
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .children(confirmation)
            .children(queue_block)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(kit::section_heading("Posts de oferta"))
                    .child(
                        Button::new("new-post")
                            .label("Novo post")
                            .primary()
                            .small()
                            .disabled(self.busy || self.picking)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.picking = true;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_sm().text_color(t.text2).child(
                "Um post por link de afiliado, com o modelo do canal: o app preenche produto, \
                 preço, desconto e link, e põe \"#publi · link de afiliado\" no fim. Edite, confira \
                 os avisos e copie para colar no canal, ou publique direto num canal do Telegram, \
                 do Pinterest ou do Instagram.",
            ))
            .children(self.picking.then(|| self.render_picker(cx)))
            .children(editing)
            .when(!self.loaded, |section| section.child(kit::reading("os posts", cx)))
            .when(self.loaded && none, |section| {
                section.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child("Nenhum post ainda."),
                )
            })
            .child(rows)
    }
}
