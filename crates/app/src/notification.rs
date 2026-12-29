//! What a system notification is about, carried in its tag so that clicking
//! it opens that (#262).

use mascate_kernel::RecordId;

use crate::destination::Destination;
use crate::parts::Place;

/// The tag of a notification that clicking takes to `destination`. `unique`
/// tells apart notifications about the same thing: a newer one with the same
/// tag replaces the older.
pub fn tag(destination: &Destination, unique: &str) -> String {
    let about = match destination {
        Destination::Order(id) => format!("order/{id}"),
        Destination::Product(product) => format!("product/{product}"),
        Destination::Question(id) => format!("questions/{id}"),
        Destination::Place(Place::Questions) => "questions/".into(),
        Destination::Place(Place::Reputation) => "reputation/".into(),
        _ => "orders/".into(),
    };
    format!("{about}\n{unique}")
}

/// Where clicking the notification tagged `tag` goes; `None` for one that
/// only brings the window back.
pub fn destination(tag: &str) -> Option<Destination> {
    let (about, _) = tag.split_once('\n')?;
    let (kind, id) = about.split_once('/')?;
    match kind {
        "order" => Some(Destination::Order(id.to_owned().into())),
        "product" => id.parse::<RecordId>().ok().map(Destination::Product),
        "questions" if id.is_empty() => Some(Destination::Place(Place::Questions)),
        "questions" => Some(Destination::Question(id.to_owned().into())),
        "reputation" => Some(Destination::Place(Place::Reputation)),
        "orders" => Some(Destination::Place(Place::Orders)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_says_where_clicking_goes() {
        for about in [
            Destination::Order("MLB/1".into()),
            Destination::Order("2000009876".into()),
            Destination::Product(RecordId::from_u128(7)),
            Destination::Question("13000000001".into()),
            Destination::Place(Place::Questions),
            Destination::Place(Place::Reputation),
            Destination::Place(Place::Orders),
        ] {
            let tagged = tag(&about, "line-1");
            assert_eq!(destination(&tagged), Some(about), "{tagged}");
        }
        assert_eq!(destination("some-other-tag"), None);
    }
}
