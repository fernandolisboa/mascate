//! A post going out: the confirmation that shows it whole, publishing it now,
//! scheduling it, and what became of one whose fate is unknown.

use chrono::{NaiveDate, NaiveTime, Utc};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Window, div};
use mascate_kernel::{PlatformError, RecordId, Timestamp};
use mascate_marketing::{
    ChannelKind, LATE_AFTER_MINUTES, PostError, PostImage, PostStatus, PostTime, PublishFailure,
    PublishRequest, UpcomingEvent, promises_in,
};

use super::wording::{
    INSTAGRAM_CAPTION, limit_note, offer_line, pin_detail, post_failure, where_it_goes,
};
use super::{OfferPostsSection, PostChanges, offer_posts};
use crate::appearance::look;
use crate::controls::{Button, Input};
use crate::destination;
use crate::forms::{Outcome, day_text};
use crate::kit::{self, Framed as _};
use crate::post_destinations;
use crate::post_queue::{post_time, typed_moment};
use crate::result_promises::promise_text;
use crate::sales_events::{event_date_text, sales_events};
use crate::table::scaled;

/// A post waiting for the owner to confirm it goes out, now or at a time.
pub(super) struct Confirming {
    pub(super) request: PublishRequest,
    /// The Platform of the post's Program, as the post names it.
    pub(super) platform: String,
    /// Set when it is to be scheduled.
    pub(super) schedule: Option<ScheduleChoice>,
}

#[derive(Clone)]
pub(super) struct ScheduleChoice {
    channel: RecordId,
    /// The channel's next free posting time; `None` without posting times.
    next_free: Option<Timestamp>,
    /// The owner types a day and time instead.
    picking: bool,
    /// The Sales Events coming soon, whose dates the owner can pick.
    events: Vec<UpcomingEvent>,
}

/// How far ahead the Sales Events offered when scheduling are.
const EVENTS_OFFERED_DAYS: u32 = 60;

/// How many Sales Events scheduling offers at most.
const EVENTS_OFFERED: usize = 4;

/// The time a post scheduled for an event's day starts at, when its
/// channel has no posting times.
const EVENT_POST_TIME: NaiveTime = NaiveTime::from_hms_opt(8, 0, 0).expect("a valid time");

/// The text that will go out, with its Result Promises said again right
/// before the owner confirms.
fn going_out(request: &PublishRequest, cx: &App) -> AnyElement {
    let t = look(cx).tokens;
    v_flex()
        .gap_1()
        .child(
            div()
                .p_3()
                .framed(&t)
                .border_color(t.border)
                .text_sm()
                .child(request.text().to_owned()),
        )
        .children(
            promises_in(request.text())
                .iter()
                .map(|promise| kit::info_notice(promise_text(promise), cx)),
        )
        .into_any_element()
}

/// Closes the confirmation; nothing goes out.
fn cancel_confirmation(cx: &mut Context<OfferPostsSection>) -> Button {
    Button::new("cancel-publish")
        .label("Cancelar")
        .ghost()
        .small()
        .on_click(cx.listener(|this, _, _, cx| {
            this.confirming = None;
            cx.notify();
        }))
}

impl OfferPostsSection {
    /// Saves the editor's post, then asks to confirm it goes out now, or
    /// with `scheduling` at a time.
    pub(super) fn confirm_editing(
        &mut self,
        scheduling: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_then(window, cx, move |this, post, window, cx| {
            this.prepare(post.id, scheduling, window, cx)
        });
    }

    /// Checks the post `id` for its channel and shows what will go out,
    /// waiting for the owner to confirm; with `scheduling`, with the
    /// channel's next free time to confirm it for.
    pub(super) fn prepare(
        &mut self,
        id: RecordId,
        scheduling: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        self.outcome = None;
        self.busy = true;
        let calendar = sales_events(cx);
        let working = cx.background_executor().spawn(async move {
            let request = posts.prepare(id).await?;
            let draft = posts.post(id).await?.draft;
            let schedule = if scheduling {
                let channel = draft.channel;
                let next_free = posts.next_free(channel, Some(id)).await?;
                let mut events = match calendar {
                    // The dates only help to pick: an unreadable calendar
                    // never stops the scheduling.
                    Some(calendar) => calendar
                        .upcoming(Utc::now(), EVENTS_OFFERED_DAYS)
                        .await
                        .unwrap_or_else(|error| {
                            mascate_platform::log_error!(
                                "could not read the Sales Events: {error}"
                            );
                            Vec::new()
                        }),
                    None => Vec::new(),
                };
                events.truncate(EVENTS_OFFERED);
                Some(ScheduleChoice {
                    channel,
                    next_free,
                    picking: next_free.is_none(),
                    events,
                })
            } else {
                None
            };
            Ok::<_, PostError>(Confirming {
                request,
                platform: draft.facts.platform,
                schedule,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let prepared = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match prepared {
                    Ok(confirming) => {
                        this.when
                            .update(cx, |field, cx| field.set_value("", window, cx));
                        this.confirming = Some(confirming);
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(post_failure(&error).into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The owner confirmed: the post goes to its destination, once.
    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self
            .confirming
            .as_ref()
            .map(|confirming| confirming.request.kind())
        else {
            return;
        };
        let (Some(posts), Some(destination)) =
            (offer_posts(cx), post_destinations::adapter(kind, cx))
        else {
            return;
        };
        let Some(Confirming { request, .. }) = self.confirming.take() else {
            return;
        };
        let channel = request.channel().to_owned();
        self.outcome = None;
        self.busy = true;
        let working = cx
            .background_executor()
            .spawn(async move { posts.publish(destination.as_ref(), request.confirm()).await });
        cx.spawn_in(window, async move |this, cx| {
            let published = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.outcome = Some(match published {
                    Ok(post) => {
                        if this
                            .editor
                            .as_ref()
                            .is_some_and(|editor| editor.post == Some(post.id))
                            && !post.status.editable()
                        {
                            this.editor = None;
                        }
                        match (&post.status, &post.failure) {
                            (PostStatus::Sent, _) => {
                                Outcome::Done(format!("Post publicado em {channel}.").into())
                            }
                            (_, Some(failure)) => {
                                if *failure == PublishFailure::Expired {
                                    post_destinations::expired(kind, cx);
                                }
                                Outcome::Failed(
                                    post_destinations::publish_failure(kind, failure).into(),
                                )
                            }
                            (_, None) => Outcome::Failed("O post não saiu.".into()),
                        }
                    }
                    Err(error) => Outcome::Failed(post_failure(&error).into()),
                });
                cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The owner found the unconfirmed post `id` in the channel.
    pub(super) fn mark_published(
        &mut self,
        id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        self.busy = true;
        let working = cx
            .background_executor()
            .spawn(async move { posts.mark_published(id).await });
        cx.spawn_in(window, async move |this, cx| {
            let marked = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.outcome = Some(match marked {
                    Ok(_) => Outcome::Done("Post marcado como publicado.".into()),
                    Err(error) => Outcome::Failed(post_failure(&error).into()),
                });
                cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks the destination what became of the unconfirmed post `id`.
    pub(super) fn check_fate(
        &mut self,
        id: RecordId,
        kind: ChannelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(posts), Some(destination)) =
            (offer_posts(cx), post_destinations::adapter(kind, cx))
        else {
            return;
        };
        self.busy = true;
        self.outcome = None;
        let working = cx
            .background_executor()
            .spawn(async move { posts.check_fate(destination.as_ref(), id).await });
        cx.spawn_in(window, async move |this, cx| {
            let checked = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let name = post_destinations::destination_name(kind).unwrap_or("canal");
                this.outcome = Some(match checked {
                    Ok(post) => match post.status {
                        PostStatus::Sent => {
                            Outcome::Done(format!("O {name} confirmou: o post saiu.").into())
                        }
                        PostStatus::Failed => Outcome::Done(
                            format!(
                                "O {name} confirmou que o post não saiu. Publique de novo quando \
                                 quiser."
                            )
                            .into(),
                        ),
                        _ => Outcome::Failed(
                            format!(
                                "O {name} ainda não sabe dizer se o post saiu. Confira o perfil \
                                 ou tente de novo daqui a pouco."
                            )
                            .into(),
                        ),
                    },
                    Err(PostError::FateUnread(error)) => {
                        if error == PlatformError::Expired {
                            post_destinations::expired(kind, cx);
                        }
                        Outcome::Failed(post_destinations::fate_failure(kind, &error).into())
                    }
                    Err(error) => Outcome::Failed(post_failure(&error).into()),
                });
                cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The owner confirmed the post for the time picked: it waits in the
    /// queue. A time the queue refuses keeps the confirmation open to pick
    /// another.
    fn schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        let Some(Confirming {
            request,
            schedule: Some(choice),
            ..
        }) = self.confirming.as_ref()
        else {
            return;
        };
        let when = if choice.picking {
            match typed_moment(&self.when.read(cx).value(), Utc::now()) {
                Some(at) => PostTime::At(at),
                None => {
                    self.outcome = Some(Outcome::Failed(
                        "Digite o dia e a hora como 16/10 19:30, no horário de Brasília.".into(),
                    ));
                    cx.notify();
                    return;
                }
            }
        } else {
            PostTime::NextFree
        };
        let (confirmed, channel) = (request.clone().confirm(), request.channel().to_owned());
        self.outcome = None;
        self.busy = true;
        let working = cx
            .background_executor()
            .spawn(async move { posts.schedule(confirmed, when).await });
        cx.spawn_in(window, async move |this, cx| {
            let scheduled = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match scheduled {
                    Ok(post) => {
                        this.confirming = None;
                        if this
                            .editor
                            .as_ref()
                            .is_some_and(|editor| editor.post == Some(post.id))
                        {
                            this.editor = None;
                        }
                        let at = post.scheduled_at.map(post_time).unwrap_or_default();
                        this.outcome = Some(Outcome::Done(
                            format!(
                                "Post agendado para {at} em {channel}: sai sozinho na hora, com \
                                 o app aberto ou na bandeja."
                            )
                            .into(),
                        ));
                    }
                    Err(error) => {
                        let retry = matches!(
                            error,
                            PostError::PastTime
                                | PostError::TimeTaken
                                | PostError::NoPostingTimes
                                | PostError::OldPrice
                        );
                        if !retry {
                            this.confirming = None;
                        }
                        this.outcome = Some(Outcome::Failed(post_failure(&error).into()));
                    }
                }
                cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Takes the post `id` out of the queue, as a draft.
    pub(super) fn unschedule(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        self.busy = true;
        let working = cx
            .background_executor()
            .spawn(async move { posts.unschedule(id).await });
        cx.spawn_in(window, async move |this, cx| {
            let taken = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.outcome = Some(match taken {
                    Ok(_) => Outcome::Done(
                        "Post tirado da fila: ficou como rascunho e não sai sozinho.".into(),
                    ),
                    Err(error) => Outcome::Failed(post_failure(&error).into()),
                });
                cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Pauses or resumes the queue.
    pub(super) fn set_paused(&mut self, paused: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(posts) = offer_posts(cx) else {
            return;
        };
        self.busy = true;
        let working = cx
            .background_executor()
            .spawn(async move { posts.set_queue_paused(paused).await });
        cx.spawn_in(window, async move |this, cx| {
            let set = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.outcome = Some(match (set, paused) {
                    (Ok(()), true) => Outcome::Done(
                        "Publicação pausada: nenhum post sai sozinho até você retomar.".into(),
                    ),
                    (Ok(()), false) => Outcome::Done(
                        format!(
                            "Publicação retomada: os posts agendados saem na hora, e os \
                             atrasados mais de {LATE_AFTER_MINUTES} minutos esperam você."
                        )
                        .into(),
                    ),
                    (Err(error), _) => Outcome::Failed(post_failure(&error).into()),
                });
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// What will go out, and when, for the owner to confirm.
    /// Fills the day and time to schedule with a Sales Event's `date`, at
    /// the channel's first posting time, for the owner to confirm or change.
    fn pick_event_day(&mut self, date: NaiveDate, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Confirming {
            schedule: Some(choice),
            ..
        }) = self.confirming.as_mut()
        else {
            return;
        };
        choice.picking = true;
        let time = self
            .channels
            .iter()
            .find(|channel| channel.id == choice.channel)
            .and_then(|channel| channel.posting_times.first().copied())
            .unwrap_or(EVENT_POST_TIME);
        let moment = format!("{} {}", day_text(date), time.format("%H:%M"));
        self.when
            .update(cx, |field, cx| field.set_value(moment, window, cx));
        cx.notify();
    }

    pub(super) fn render_confirmation(
        &self,
        confirming: &Confirming,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let request = &confirming.request;
        let off = post_destinations::publishing_off(request.kind(), cx);
        let picture = match request.image() {
            Some(PostImage::File(path)) => format!(
                "Foto: {}",
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            Some(PostImage::Url(url)) => format!("Foto da plataforma: {url}"),
            None => "Sem foto: o Telegram mostra a prévia do link.".to_owned(),
        };
        let offer = offer_line(&confirming.platform);
        let Some(choice) = confirming.schedule.as_ref() else {
            return self.render_publish_now(request, offer, picture, off, cx);
        };
        let pick = |label: String, picking: bool, index: usize| {
            let chip = Button::new(("schedule-choice", index))
                .label(label)
                .small()
                .disabled(self.busy);
            if picking == choice.picking {
                chip.primary()
            } else {
                chip.ghost()
            }
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Confirming {
                    schedule: Some(choice),
                    ..
                }) = this.confirming.as_mut()
                {
                    choice.picking = picking;
                }
                cx.notify();
            }))
        };
        let choices = h_flex()
            .gap_1()
            .flex_wrap()
            .children(choice.next_free.map(|at| {
                pick(
                    format!("Próximo horário livre: {}", post_time(at)),
                    false,
                    0,
                )
            }))
            .child(pick("Escolher dia e hora".into(), true, 1));
        let events = (!choice.events.is_empty()).then(|| {
            h_flex()
                .gap_1()
                .flex_wrap()
                .items_center()
                .child(div().text_xs().text_color(t.text2).child("Datas de venda:"))
                .children(choice.events.iter().enumerate().map(|(index, near)| {
                    let date = near.date;
                    Button::new(("schedule-event", index))
                        .label(format!(
                            "{}: {}",
                            near.event.name,
                            event_date_text(near.date)
                        ))
                        .ghost()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_event_day(date, window, cx)
                        }))
                }))
        });
        v_flex()
            .gap_2()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.raised)
            .child(
                div()
                    .font_medium()
                    .child(format!("Agendar {}?", where_it_goes(request))),
            )
            .child(div().text_sm().child(offer))
            .children(
                pin_detail(request).map(|detail| div().text_xs().text_color(t.text2).child(detail)),
            )
            .child(choices)
            .children(events)
            .when(choice.next_free.is_none(), |panel| {
                panel.child(div().text_xs().text_color(t.text2).child(destination::text(
                    "Este canal não tem horários de publicação: escolha dia e hora, ou defina os \
                     horários do canal em Divulgação › Canais.",
                    cx,
                )))
            })
            .when(choice.picking, |panel| {
                panel.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().w(scaled(180.)).child(Input::new(&self.when).small()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.text2)
                                .child("Dia e hora no horário de Brasília."),
                        ),
                )
            })
            .child(div().text_xs().text_color(t.text2).child(picture))
            .child(going_out(request, cx))
            .child(div().text_xs().text_color(t.text2).child(format!(
                "Na hora marcada o post sai sozinho, uma vez, do jeito que está acima, com o app \
                 aberto ou na bandeja. Se a hora passar de {LATE_AFTER_MINUTES} minutos sem ele \
                 sair, ele espera você. Editar o post tira ele da fila."
            )))
            .children(
                limit_note(request.kind())
                    .map(|note| div().text_xs().text_color(t.text2).child(note)),
            )
            .children(off.map(|why| {
                kit::info_notice(format!("{why} Enquanto isso, o post agendado não sai."), cx)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("confirm-schedule")
                            .label("Confirmar e agendar")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.schedule(window, cx))),
                    )
                    .child(cancel_confirmation(cx)),
            )
            .into_any_element()
    }

    /// "Publicar agora", for the owner to confirm.
    fn render_publish_now(
        &self,
        request: &PublishRequest,
        offer: String,
        picture: String,
        off: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_2()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.raised)
            .child(
                div()
                    .font_medium()
                    .child(format!("Publicar agora {}?", where_it_goes(request))),
            )
            .child(div().text_sm().child(offer))
            .children(
                pin_detail(request).map(|detail| div().text_xs().text_color(t.text2).child(detail)),
            )
            .child(div().text_xs().text_color(t.text2).child(picture))
            .child(going_out(request, cx))
            .child(div().text_xs().text_color(t.text2).child(match request.kind() {
                ChannelKind::Pinterest => {
                    "O texto acima vira a descrição do Pin, uma vez, e o Pin fica na pasta: o app \
                     não apaga Pins. Com o acesso Trial do app, o Pin aparece só para você, até o \
                     Pinterest aprovar o acesso Standard."
                }
                ChannelKind::Instagram => INSTAGRAM_CAPTION,
                _ => {
                    "O post sai do jeito que está acima, uma vez, e fica no canal: o app não \
                     apaga posts do Telegram."
                }
            }))
            .children(off.map(|why| kit::error_notice(why, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("confirm-publish")
                            .label("Confirmar e publicar")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy || off.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.publish(window, cx))),
                    )
                    .child(cancel_confirmation(cx)),
            )
            .into_any_element()
    }

    /// The kind of the channel `channel` names, while it exists.
    pub(super) fn kind_of(&self, channel: RecordId) -> Option<ChannelKind> {
        self.channels
            .iter()
            .find(|known| known.id == channel)
            .map(|known| known.kind)
    }
}
