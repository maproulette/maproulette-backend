use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;

/// The sort key of the last item on the previous page of a list. It's sent to
/// clients as base64url-encoded JSON, which they treat as an opaque string. It
/// isn't signed, but a client that changes it can only move to another position
/// in a list it's allowed to read, so this isn't a security risk.
#[derive(Debug, PartialEq)]
pub struct Cursor<K>(pub K);

impl<K: Serialize> Cursor<K> {
    pub fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&self.0).expect("keys serialize"))
    }
}

impl<'de, K: DeserializeOwned> Deserialize<'de> for Cursor<K> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Cursor<K>, D::Error> {
        let s = String::deserialize(d)?;
        URL_SAFE_NO_PAD
            .decode(s)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .map(Cursor)
            .ok_or_else(|| D::Error::custom("isn't a cursor from this list"))
    }
}

/// A page size from 1 to `MAX`, or `DEFAULT` when the query leaves it out.
/// Declare it in a list's query DTO with `#[serde(default)]`, and give it
/// `#[param(default = .., maximum = ..)]` so the OpenAPI document shows the
/// limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit<const DEFAULT: u32, const MAX: u32>(pub u32);

impl<const DEFAULT: u32, const MAX: u32> Default for Limit<DEFAULT, MAX> {
    fn default() -> Self {
        Limit(DEFAULT)
    }
}

impl<'de, const DEFAULT: u32, const MAX: u32> Deserialize<'de> for Limit<DEFAULT, MAX> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match u32::deserialize(d)? {
            n if (1..=MAX).contains(&n) => Ok(Limit(n)),
            _ => Err(D::Error::custom(format!("must be from 1 to {MAX}"))),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass this as `cursor` to get the next page. If it's null, this is the last page.
    #[schema(required = true)]
    pub next_cursor: Option<String>,
}

/// A page of a feed. Unlike a `Page`, a feed has no last page: `next_cursor` is
/// where the next poll starts, even when there's nothing more yet.
#[derive(Serialize, ToSchema)]
pub struct FeedPage<T> {
    pub items: Vec<T>,
    /// Pass this as `cursor` to get what comes after this page. Fewer than `limit` items
    /// means there's nothing more for now.
    pub next_cursor: String,
}

impl<T> Page<T> {
    /// Makes a page from the results of a query with `LIMIT limit + 1`.
    /// The extra row isn't returned, it's just used to determine if there
    /// is another page after this one. `key` returns an item's sort key,
    /// which is needed to build the next cursor.
    pub fn new<K: Serialize>(mut items: Vec<T>, limit: u32, key: impl Fn(&T) -> K) -> Page<T> {
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next_cursor = match items.last() {
            Some(last) if more => Some(Cursor(key(last)).encode()),
            _ => None,
        };
        Page { items, next_cursor }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip() {
        let encoded = Cursor((2, 17)).encode();
        // the feed's `cursor=now` relies on this
        assert!(encoded.starts_with('W'));
        let decoded: Cursor<(i32, i64)> = serde_json::from_value(encoded.into()).unwrap();
        assert_eq!(decoded, Cursor((2, 17)));
    }

    #[test]
    fn rejects_strings_that_arent_cursors() {
        for s in ["", "!!", "bm90IGpzb24", "WyJhIl0"] {
            let result = serde_json::from_value::<Cursor<(i32,)>>(s.into());
            assert!(result.is_err(), "{s:?}");
        }
    }

    #[test]
    fn limits_are_bounded() {
        let parse = |n: u32| serde_json::from_value::<Limit<20, 100>>(n.into()).map(|l| l.0);
        assert_eq!(parse(1).unwrap(), 1);
        assert_eq!(parse(100).unwrap(), 100);
        assert!(parse(0).is_err());
        assert!(parse(101).is_err());
        assert_eq!(Limit::<20, 100>::default().0, 20);
    }

    #[test]
    fn pages_have_a_cursor_only_when_theres_more() {
        let page = Page::new(vec![1, 2, 3], 2, |n| *n);
        assert_eq!(page.items, [1, 2]);
        assert_eq!(page.next_cursor, Some(Cursor(2).encode()));

        let page = Page::new(vec![1, 2], 2, |n| *n);
        assert_eq!(page.items, [1, 2]);
        assert_eq!(page.next_cursor, None);
    }
}
