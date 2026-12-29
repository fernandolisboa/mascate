//! The posting queue as the app runs it (#104, #157): a turn every minute,
//! for as long as the app runs, window open or not, the first one at start.
//! A turn sends the Offer Posts due through each destination whose
//! Connection is up, and always sets aside, for the owner, what is late or
//! has an expired price.

use std::time::Duration;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use gpui_kit::{App, BorrowAppContext as _};
use mascate_kernel::{ThreadPause, Timestamp, brasilia};
use mascate_marketing::{PostError, PostQueue, QueueRound};

use crate::background::{self, Failure, Job, Party};
use crate::forms::count;
use crate::offer_posts::{PostChanges, offer_posts, post_failure};
use crate::post_destinations;

/// How often the queue looks for due posts.
const EVERY: Duration = Duration::from_secs(60);

/// Starts the queue's turns.
pub fn start(cx: &mut App) {
    if offer_posts(cx).is_none() {
        return;
    }
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        loop {
            let turn = cx.update(|cx| {
                let posts = offer_posts(cx)?;
                let destinations = post_destinations::connected(cx);
                Some(cx.background_executor().spawn(async move {
                    let round = posts.send_due(&destinations, &ThreadPause).await?;
                    Ok::<_, PostError>((round, posts.queue().await?))
                }))
            });
            if let Some(turn) = turn {
                let outcome = turn.await;
                cx.update(|cx| match outcome {
                    Ok((round, queue)) => {
                        background::ran(Job::Posts, failed(&round, &queue), cx);
                        for &kind in &round.expired {
                            post_destinations::expired(kind, cx);
                        }
                        if !round.expired.is_empty() {
                            background::connections_expired(cx);
                        }
                        if round.held > 0 || !round.posts.is_empty() || !round.limited.is_empty() {
                            cx.update_default_global::<PostChanges, _>(|changes, _| changes.0 += 1);
                        }
                    }
                    Err(error) => background::ran(
                        Job::Posts,
                        vec![(Party::App, post_failure(&error).into())],
                        cx,
                    ),
                });
            }
            executor.timer(EVERY).await;
        }
    })
    .detach();
}

/// What keeps the posts of the queue from going out after a turn: those that
/// wait for the owner in Divulgação, and why the ones due did not go.
fn failed(round: &QueueRound, queue: &PostQueue) -> Vec<(Party, Failure)> {
    let waiting = [
        (queue.failed.len(), "não publicado", "não publicados"),
        (
            queue.unconfirmed.len(),
            "sem confirmação",
            "sem confirmação",
        ),
        (
            queue.waiting.len(),
            "atrasado ou com preço vencido",
            "atrasados ou com preço vencido",
        ),
    ];
    let counts: Vec<String> = waiting
        .into_iter()
        .filter(|(posts, ..)| *posts > 0)
        .map(|(posts, one, many)| count(posts, one, many))
        .collect();
    let mut texts = Vec::new();
    if !counts.is_empty() {
        texts.push(format!(
            "Posts esperando você em Divulgação › Posts: {}.",
            counts.join(", ")
        ));
    }
    texts.extend(
        round
            .skipped
            .iter()
            .map(|(_, error)| format!("Um post não saiu na hora: {}", post_failure(error))),
    );
    texts
        .into_iter()
        .map(|text| (Party::App, text.into()))
        .collect()
}

/// When a post goes out, as the owner reads it, on Brasília's clock: "qui,
/// 16/10 às 08:00".
pub fn post_time(at: Timestamp) -> String {
    let local = at.with_timezone(&brasilia());
    format!(
        "{}, {}",
        short_weekday(local.weekday()),
        local.format("%d/%m às %H:%M")
    )
}

/// "seg", "sáb": a weekday as dates show it.
pub fn short_weekday(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "seg",
        Weekday::Tue => "ter",
        Weekday::Wed => "qua",
        Weekday::Thu => "qui",
        Weekday::Fri => "sex",
        Weekday::Sat => "sáb",
        Weekday::Sun => "dom",
    }
}

/// A time of day as the owner types it: `8`, `8h`, `8h30`, `08:30`.
fn typed_time(text: &str) -> Option<NaiveTime> {
    let text = text.trim().to_lowercase();
    let (hour, minute) = match text.split_once([':', 'h']) {
        Some((hour, minute)) => (hour, minute),
        None => (text.as_str(), ""),
    };
    let hour: u32 = hour.trim().parse().ok()?;
    let minute: u32 = match minute.trim() {
        "" => 0,
        minute if minute.len() == 2 => minute.parse().ok()?,
        _ => return None,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

/// Posting times typed with commas or spaces between them, as `8h, 12:30`.
/// `Err` names the first one that is not a time.
pub fn typed_times(text: &str) -> Result<Vec<NaiveTime>, String> {
    text.split([',', ';', ' '])
        .filter(|part| !part.trim().is_empty())
        .map(|part| typed_time(part).ok_or_else(|| part.trim().to_owned()))
        .collect()
}

/// Posting times as the owner reads and types them: "08:00, 12:00".
pub fn times_text(times: &[NaiveTime]) -> String {
    times
        .iter()
        .map(|time| time.format("%H:%M").to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A day and time as the owner types it, on Brasília's clock: `16/10
/// 19:30` in the year of `now`, or `16/10/2027 19:30`.
pub fn typed_moment(text: &str, now: Timestamp) -> Option<Timestamp> {
    let (day, time) = text.trim().split_once(char::is_whitespace)?;
    let time = typed_time(time)?;
    let mut parts = day.trim().split('/');
    let (day, month) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let year = match parts.next() {
        Some(year) => year.parse().ok()?,
        None => now.with_timezone(&brasilia()).year(),
    };
    if parts.next().is_some() {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    NaiveDateTime::new(date, time)
        .and_local_timezone(brasilia())
        .single()
        .map(|at| at.to_utc())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use mascate_kernel::RecordId;
    use mascate_marketing::{OfferFacts, OfferPost, PostDraft, PostStatus};

    use super::*;

    fn time(hour: u32, minute: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hour, minute, 0).unwrap()
    }

    #[test]
    fn posts_the_queue_could_not_publish_are_told_until_the_owner_deals_with_them() {
        let post = |status: PostStatus| OfferPost {
            id: RecordId::from_u128(1),
            draft: PostDraft {
                channel: RecordId::from_u128(2),
                facts: OfferFacts {
                    link_id: RecordId::from_u128(3),
                    link: "https://example.com".into(),
                    product: "Fone Bluetooth".into(),
                    platform: "Hotmart".into(),
                    price: None,
                    image: None,
                    price_needs_time: false,
                    forbidden_contacts: Vec::new(),
                },
                text: "Oferta".into(),
            },
            status,
            copied_at: None,
            scheduled_at: None,
            sent: None,
            failure: None,
            created_at: Timestamp::UNIX_EPOCH,
            updated_at: Timestamp::UNIX_EPOCH,
        };
        let told = |round: &QueueRound, queue: &PostQueue| -> Vec<String> {
            failed(round, queue)
                .into_iter()
                .map(|(_, failure)| failure.text)
                .collect()
        };

        let quiet = QueueRound::default();
        assert!(told(&quiet, &PostQueue::default()).is_empty());
        let queue = PostQueue {
            failed: vec![post(PostStatus::Failed), post(PostStatus::Failed)],
            waiting: vec![post(PostStatus::Late)],
            ..PostQueue::default()
        };
        assert_eq!(
            told(&quiet, &queue),
            [
                "Posts esperando você em Divulgação › Posts: 2 não publicados, 1 atrasado ou com preço \
                 vencido."
            ]
        );
        let round = QueueRound {
            skipped: vec![(RecordId::from_u128(1), PostError::OldPrice)],
            ..QueueRound::default()
        };
        assert!(told(&round, &PostQueue::default())[0].starts_with("Um post não saiu na hora: "));
    }

    #[test]
    fn posting_times_read_the_way_the_owner_writes_them() {
        assert_eq!(
            typed_times("8, 12h, 19h30; 21:00  07:05"),
            Ok(vec![
                time(8, 0),
                time(12, 0),
                time(19, 30),
                time(21, 0),
                time(7, 5)
            ])
        );
        assert_eq!(typed_times(""), Ok(Vec::new()));
        assert_eq!(typed_times("8, 25h"), Err("25h".to_owned()));
        assert_eq!(typed_times("8:5"), Err("8:5".to_owned()));
        assert_eq!(typed_times("meio-dia"), Err("meio-dia".to_owned()));
        assert_eq!(times_text(&[time(8, 0), time(19, 30)]), "08:00, 19:30");
    }

    #[test]
    fn a_typed_moment_is_on_brasilias_clock() {
        let now = brasilia()
            .with_ymd_and_hms(2026, 10, 14, 9, 0, 0)
            .unwrap()
            .to_utc();
        let expected = brasilia()
            .with_ymd_and_hms(2026, 10, 16, 19, 30, 0)
            .unwrap()
            .to_utc();
        assert_eq!(typed_moment("16/10 19:30", now), Some(expected));
        assert_eq!(typed_moment(" 16/10/2026 19h30 ", now), Some(expected));
        assert_eq!(typed_moment("31/02 19:30", now), None);
        assert_eq!(typed_moment("16/10", now), None);
        assert_eq!(typed_moment("16/10/2026/1 19:30", now), None);
        assert_eq!(post_time(expected), "sex, 16/10 às 19:30");
    }
}
