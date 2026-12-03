//! Request extractors whose rejections are `Error`s, so they render as problem documents like
//! every other error. Handlers use these instead of axum's `Json`, `Path` and `Query`, which
//! reject with plain text.

use std::fmt::Display;
use std::str::FromStr;

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{FromRequest, FromRequestParts};
use axum::http::StatusCode;
use axum::http::request::Parts;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};

use crate::error::{Error, FieldError};

/// Path parameters. A value that doesn't parse (`/challenges/abc`) is a 404: no such resource.
#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(Error))]
pub struct Path<T>(pub T);

impl From<PathRejection> for Error {
    fn from(rejection: PathRejection) -> Error {
        match rejection {
            PathRejection::FailedToDeserializePathParams(_) => Error::NotFound,
            // The route and the handler's parameters disagree: a bug, not a bad request.
            r => Error::Unexpected(anyhow::anyhow!(r.body_text())),
        }
    }
}

/// Query parameters, deserialized into `T`. If a parameter's value doesn't parse, the response
/// is a 422 whose error names the parameter. Give query DTOs `#[serde(deny_unknown_fields)]`, so
/// that an unknown parameter is rejected the same way.
pub struct Query<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Query<T> {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Query<T>, Error> {
        let query = parts.uri.query().unwrap_or_default();
        let params = serde_urlencoded::Deserializer::new(form_urlencoded::parse(query.as_bytes()));
        serde_path_to_error::deserialize(params)
            .map(Query)
            .map_err(|e| {
                let message = e.inner().to_string();
                // missing and repeated parameters are reported at the root path, "."
                let error = match e.path().to_string() {
                    p if p == "." => FieldError::message(message),
                    p => FieldError::parameter(p, message),
                };
                Error::Validation(vec![error])
            })
    }
}

/// A query parameter holding a comma-separated list, like `?challenge_id=1,2,3`.
///
/// An empty parameter value like `?challenge_id=` or a malformed list like `?challenge_id=1,,2`
/// results in a parse error.
#[derive(Debug, PartialEq)]
pub struct CommaSeparated<T>(pub Vec<T>);

impl<T> Default for CommaSeparated<T> {
    fn default() -> Self {
        CommaSeparated(Vec::new())
    }
}

impl<'de, T: FromStr> Deserialize<'de> for CommaSeparated<T>
where
    T::Err: Display,
{
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .split(',')
            .map(|item| {
                item.parse()
                    .map_err(|e| D::Error::custom(format!("{item:?}: {e}")))
            })
            .collect::<Result<_, _>>()
            .map(CommaSeparated)
    }
}

/// A JSON request body. Needs `Content-Type: application/json` (or another `+json` type).
/// Malformed JSON is a 400. JSON that doesn't fit `T` (a missing or unknown member, a wrong type)
/// is a 422 whose message names the member.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(Error))]
pub struct JsonBody<T>(pub T);

impl From<JsonRejection> for Error {
    fn from(rejection: JsonRejection) -> Error {
        match rejection {
            JsonRejection::JsonDataError(e) => {
                Error::Validation(vec![FieldError::message(e.body_text())])
            }
            JsonRejection::JsonSyntaxError(e) => Error::BadRequest(e.body_text()),
            JsonRejection::MissingJsonContentType(_) => {
                Error::UnsupportedMediaType("Expected Content-Type: application/json".into())
            }
            r if r.status() == StatusCode::PAYLOAD_TOO_LARGE => Error::PayloadTooLarge,
            r => Error::BadRequest(r.body_text()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::header;
    use serde::Deserialize;

    use crate::routes::pagination::Limit;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Input {
        name: String,
        tags: Vec<Tag>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Tag {
        #[serde(rename = "a/b")]
        value: u8,
    }

    async fn extract(content_type: Option<&str>, body: &str) -> Result<Input, Error> {
        let mut req = Request::builder().method("POST").uri("/");
        if let Some(ct) = content_type {
            req = req.header(header::CONTENT_TYPE, ct);
        }
        let req = req.body(Body::from(body.to_owned())).unwrap();
        JsonBody::<Input>::from_request(req, &()).await.map(|b| b.0)
    }

    fn field_errors(result: Result<Input, Error>) -> Vec<(Option<String>, String)> {
        match result {
            Err(Error::Validation(errors)) => {
                errors.into_iter().map(|e| (e.pointer, e.message)).collect()
            }
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Params {
        #[serde(default)]
        ids: CommaSeparated<i32>,
        kind: Option<Kind>,
        archived: Option<bool>,
        #[serde(default)]
        limit: Limit<20, 100>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "snake_case")]
    enum Kind {
        Public,
        Unlisted,
    }

    async fn query(uri: &str) -> Result<Params, Error> {
        let (mut parts, _) = Request::get(uri).body(()).unwrap().into_parts();
        Query::<Params>::from_request_parts(&mut parts, &())
            .await
            .map(|q| q.0)
    }

    fn query_errors(result: Result<Params, Error>) -> Vec<(Option<String>, String)> {
        match result {
            Err(Error::Validation(errors)) => errors
                .into_iter()
                .map(|e| (e.parameter, e.message))
                .collect(),
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn parses_query_parameters() {
        let none = Params {
            ids: CommaSeparated::default(),
            kind: None,
            archived: None,
            limit: Limit(20),
        };
        assert_eq!(query("/things").await.unwrap(), none);
        assert_eq!(query("/things?").await.unwrap(), none);
        assert_eq!(
            query("/things?ids=3,1&kind=unlisted&archived=true&limit=5")
                .await
                .unwrap(),
            Params {
                ids: CommaSeparated(vec![3, 1]),
                kind: Some(Kind::Unlisted),
                archived: Some(true),
                limit: Limit(5),
            }
        );
    }

    #[tokio::test]
    async fn invalid_query_parameters_are_validation_errors() {
        for (uri, parameter) in [
            ("/things?kind=private", "kind"),
            ("/things?archived=yes", "archived"),
            ("/things?limit=0", "limit"),
            ("/things?limit=101", "limit"),
            ("/things?limit=x", "limit"),
            ("/things?color=red", "color"),
            ("/things?ids=", "ids"),
            ("/things?ids=1,,2", "ids"),
            ("/things?ids=1,x", "ids"),
        ] {
            let errors = query_errors(query(uri).await);
            assert_eq!(errors.len(), 1, "{uri}");
            assert_eq!(errors[0].0.as_deref(), Some(parameter), "{uri}");
        }
    }

    #[tokio::test]
    async fn unparseable_path_parameter_is_not_found() {
        use axum::Router;
        use axum::response::IntoResponse;
        use axum::routing::get;
        use tower::ServiceExt;

        let app = Router::new().route(
            "/things/{id}",
            get(|Path(id): Path<i32>| async move { id.to_string() }),
        );
        let get = |uri: &'static str| {
            let app = app.clone();
            async move {
                let req = Request::get(uri).body(Body::empty()).unwrap();
                app.oneshot(req).await.unwrap().into_response().status()
            }
        };
        assert_eq!(get("/things/12").await, StatusCode::OK);
        assert_eq!(get("/things/abc").await, StatusCode::NOT_FOUND);
        assert_eq!(get("/things/99999999999").await, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn accepts_json() {
        let body = r#"{"name": "x", "tags": [{"a/b": 1}]}"#;
        assert_eq!(
            extract(Some("application/json"), body).await.unwrap().name,
            "x"
        );
        let body = r#"{"name": "x", "tags": []}"#;
        assert!(
            extract(Some("application/merge-patch+json; charset=utf-8"), body)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn needs_a_json_content_type() {
        for ct in [
            None,
            Some("text/plain"),
            Some("application/x-www-form-urlencoded"),
        ] {
            let result = extract(ct, r#"{"name": "x", "tags": []}"#).await;
            assert!(
                matches!(result, Err(Error::UnsupportedMediaType(_))),
                "{ct:?}"
            );
        }
    }

    #[tokio::test]
    async fn malformed_json_is_a_bad_request() {
        for body in ["", "{", r#"{"name": "x", "tags": []} x"#, "{name: 1}"] {
            let result = extract(Some("application/json"), body).await;
            assert!(
                matches!(result, Err(Error::BadRequest(_))),
                "{body:?}: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn misfit_json_is_a_validation_error_naming_the_member() {
        let ct = Some("application/json");
        for (body, member) in [
            (r#"{"name": 1, "tags": []}"#, "name"),
            (r#"{"name": "x", "tags": [{"a/b": 300}]}"#, "tags[0].a/b"),
            (r#"{"name": "x", "tags": [], "extra": 1}"#, "extra"),
            (r#"{"tags": []}"#, "name"),
        ] {
            let errors = field_errors(extract(ct, body).await);
            assert_eq!(errors.len(), 1, "{body}");
            assert_eq!(errors[0].0, None, "{body}");
            assert!(errors[0].1.contains(member), "{body}: {}", errors[0].1);
        }
    }
}
