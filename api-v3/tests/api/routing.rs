use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::utils::{TestApp, send};

#[tokio::test]
async fn unknown_path_is_a_problem_document() {
    let res = TestApp::without_db().await.get("/api/v3/nope").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(
        res.json(),
        json!({
            "type": "about:blank",
            "title": "Not Found",
            "status": 404,
            "request_id": res.header("x-request-id"),
        })
    );
    assert_eq!(res.header("x-route"), "unmatched");
}

#[tokio::test]
async fn wrong_method_is_a_problem_document() {
    let app = TestApp::without_db().await;
    let res = send(app.request(Method::POST, "/api/v3/health")).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.header("x-route"), "/api/v3/health");
}

#[tokio::test]
async fn client_request_id_is_kept() {
    let app = TestApp::without_db().await;
    let res = send(
        app.request(Method::GET, "/api/v3/nope")
            .header("x-request-id", "client-chosen"),
    )
    .await;
    assert_eq!(res.header("x-request-id"), "client-chosen");
    assert_eq!(res.json()["request_id"], "client-chosen");
}

#[tokio::test]
async fn serves_openapi_document() {
    let res = TestApp::without_db()
        .await
        .get("/api/v3/openapi.json")
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("x-route"), "/api/v3/openapi.json");
    assert_eq!(
        res.json(),
        serde_json::to_value(maproulette::openapi()).unwrap()
    );
}

#[test]
fn openapi_refs_resolve() {
    fn refs<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(r) = m.get("$ref").and_then(|r| r.as_str()) {
                    out.push(r);
                }
                m.values().for_each(|v| refs(v, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| refs(v, out)),
            _ => {}
        }
    }
    let doc = serde_json::to_value(maproulette::openapi()).unwrap();
    let mut found = Vec::new();
    refs(&doc, &mut found);
    let missing: Vec<_> = found
        .into_iter()
        .filter(|r| doc.pointer(r.trim_start_matches('#')).is_none())
        .collect();
    assert!(missing.is_empty(), "unresolved refs: {missing:?}");
}

// utoipa defaults operationId to the handler's name, and clients generated from the spec
// (the frontend's types) break on duplicates
#[test]
fn openapi_operation_ids_are_unique() {
    let doc = serde_json::to_value(maproulette::openapi()).unwrap();
    let mut ids: Vec<&str> = doc["paths"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|item| item.as_object().unwrap().values())
        .filter_map(|op| op["operationId"].as_str())
        .collect();
    ids.sort();
    let dupes: Vec<_> = ids
        .windows(2)
        .filter(|w| w[0] == w[1])
        .map(|w| w[0])
        .collect();
    assert!(dupes.is_empty(), "duplicate operationIds: {dupes:?}");
}
