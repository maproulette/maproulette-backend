use std::convert::Infallible;

use axum::Json;
use axum::extract::{FromRequestParts, OriginalUri};
use axum::http::request::Parts;
use axum::http::{HeaderValue, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};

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

/// The URL a list was requested at. The next page link is built from this.
pub struct ListUrl(Uri);

impl<S: Send + Sync> FromRequestParts<S> for ListUrl {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<ListUrl, Infallible> {
        let OriginalUri(uri) = OriginalUri::from_request_parts(parts, state).await?;
        Ok(ListUrl(uri))
    }
}

impl ListUrl {
    /// A `Link` header pointing at the page that starts after `cursor`, constructed by taking this
    /// request's path and query and replacing only the `cursor` parameter. Clients should treat the
    /// link as opaque, since details about how it's assembled may change in the future.
    pub fn next<K: Serialize>(&self, cursor: &Cursor<K>) -> HeaderValue {
        let cursor = format!("cursor={}", cursor.encode());
        let mut query: Vec<&str> = self
            .0
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|p| !p.is_empty() && p.split('=').next() != Some("cursor"))
            .collect();
        query.push(&cursor);

        HeaderValue::try_from(format!(
            "<{}?{}>; rel=\"next\"",
            self.0.path(),
            query.join("&")
        ))
        .expect("a URI is a valid header value")
    }
}

/// A page of a list. It's sent as a JSON array of the items, with a
/// `Link: <...>; rel="next"` header if there's another page.
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<HeaderValue>,
}

impl<T> Page<T> {
    /// Makes a page from the results of a query with `LIMIT limit + 1`.
    /// The extra row isn't returned, it's just used to determine if there
    /// is another page after this one. `key` returns an item's sort key,
    /// which is needed to build the next cursor.
    pub fn new<K: Serialize>(
        mut items: Vec<T>,
        limit: u32,
        url: &ListUrl,
        key: impl Fn(&T) -> K,
    ) -> Page<T> {
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next = match items.last() {
            Some(last) if more => Some(url.next(&Cursor(key(last)))),
            _ => None,
        };
        Page { items, next }
    }

    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(f).collect(),
            next: self.next,
        }
    }
}

impl<T: Serialize> IntoResponse for Page<T> {
    fn into_response(self) -> Response {
        let link = self.next.map(|link| [(header::LINK, link)]);
        (link, Json(self.items)).into_response()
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

    fn url(s: &str) -> ListUrl {
        ListUrl(s.parse().unwrap())
    }

    #[test]
    fn pages_link_to_the_next_only_when_theres_more() {
        let page = Page::new(vec![1, 2, 3], 2, &url("/a?limit=2"), |n| *n);
        assert_eq!(page.items, [1, 2]);
        let link = format!("</a?limit=2&cursor={}>; rel=\"next\"", Cursor(2).encode());
        assert_eq!(page.next.unwrap(), link);

        let page = Page::new(vec![1, 2], 2, &url("/a?limit=2"), |n| *n);
        assert_eq!(page.items, [1, 2]);
        assert_eq!(page.next, None);
    }

    #[test]
    fn next_links_replace_the_cursor_and_keep_everything_else() {
        let next = |s: &str| url(s).next(&Cursor(7)).to_str().unwrap().to_owned();
        let c = Cursor(7).encode();
        assert_eq!(next("/a"), format!("</a?cursor={c}>; rel=\"next\""));
        assert_eq!(
            next("/a?q=caf%C3%A9+bar&cursor=now&x=1,2&&cursorish=y"),
            format!("</a?q=caf%C3%A9+bar&x=1,2&cursorish=y&cursor={c}>; rel=\"next\"")
        );
    }
}
