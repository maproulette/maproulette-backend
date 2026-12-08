//! Tests for `POST /challenges`.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

use maproulette::auth::token::Token;
use maproulette::model::ProjectId;

use crate::utils::play::now_ms;
use crate::utils::{ORIGIN, TestApp, TestResponse, User, send};

struct Fixture {
    app: TestApp,
    user: User,
    home: ProjectId,
    token: Token,
}

impl Fixture {
    /// A user with a home project and a token with `challenges:write`.
    async fn new() -> Fixture {
        let app = TestApp::spawn().await;
        let user = app.user().await;
        let home = app.home_project(&user).await;
        let (token, _) = app.credential(&user, "pat", &["challenges:write"]).await;
        Fixture {
            app,
            user,
            home,
            token,
        }
    }

    async fn create(&self, body: Value) -> TestResponse {
        let req = self.app.request(Method::POST, "/api/v3/challenges");
        send(req.bearer_auth(self.token.as_str()).json(&body)).await
    }

    async fn create_ok(&self, body: Value) -> Value {
        let res = self.create(body).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
        res.json()
    }

    async fn challenge_count(&self) -> i64 {
        sqlx::query_scalar!("SELECT count(*) AS \"n!\" FROM challenges")
            .fetch_one(&self.app.db)
            .await
            .unwrap()
    }
}

fn new_challenge() -> Value {
    json!({
        "name": "Fix websites",
        "description": "About",
        "instruction": "Check {{website}}",
        "difficulty": "normal",
        "changeset_comment": "#maproulette",
    })
}

#[tokio::test]
async fn creates_an_unlisted_challenge_in_the_home_project() {
    let f = Fixture::new().await;
    let res = f
        .create(json!({
            "name": " Fix websites ",
            "description": "About",
            "instruction": "Check {{website}}",
            "difficulty": "expert",
            "changeset_comment": "#maproulette",
            "changeset_source": "survey",
            "info_url": "https://example.com/about",
            "imagery": "EsriWorldImagery",
            "metadata": {"maproulette.org/overpass_query": "nwr[shop]"},
        }))
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let body = res.json();
    let id = body["id"].as_i64().unwrap();
    assert_eq!(res.header("location"), format!("/api/v3/challenges/{id}"));
    assert_eq!(body["name"], "Fix websites");
    assert_eq!(body["difficulty"], "expert");
    assert_eq!(body["changeset_source"], "survey");
    assert_eq!(body["info_url"], "https://example.com/about");
    assert_eq!(body["imagery"], "EsriWorldImagery");
    assert_eq!(
        body["metadata"],
        json!({"maproulette.org/overpass_query": "nwr[shop]"})
    );
    assert_eq!(body["visibility"], "unlisted");
    assert_eq!(body["paused"], false);
    assert_eq!(body["archived"], false);
    assert_eq!(body["complete"], false);
    assert_eq!(body["prioritized"], false);
    assert_eq!(body["counts"]["open"], 0);
    assert_eq!(body["tasks_refreshed_at"], Value::Null);
    assert_eq!(body["last_activity_at"], Value::Null);
    assert_eq!(
        body["owner"],
        json!({"type": "user", "id": f.user.id.0, "osm_id": f.user.osm_id.0, "name": f.user.name})
    );

    let read = f.app.get(&format!("/api/v3/challenges/{id}")).await;
    assert_eq!(read.json(), body);

    // make sure these columns are still written, since v2 still reads them
    let row = sqlx::query!(
        "SELECT parent_id, owner_id, enabled, difficulty, checkin_comment, checkin_source, \
         info_link, last_task_refresh FROM challenges WHERE id = $1",
        id as i32
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    assert_eq!(row.parent_id, f.home.0);
    assert_eq!(row.owner_id, f.user.osm_id.0);
    assert_eq!(row.enabled, Some(false));
    assert_eq!(row.difficulty, Some(3));
    assert_eq!(row.checkin_comment.as_deref(), Some("#maproulette"));
    assert_eq!(row.checkin_source.as_deref(), Some("survey"));
    assert_eq!(row.info_link.as_deref(), Some("https://example.com/about"));
    assert_eq!(row.last_task_refresh, None);
}

#[tokio::test]
async fn records_an_event() {
    let f = Fixture::new().await;
    let id = f.create_ok(new_challenge()).await["id"].as_i64().unwrap();
    let events = sqlx::query!(
        "SELECT user_id, task_id, type, data FROM events WHERE challenge_id = $1",
        id as i32
    )
    .map(|r| (r.user_id, r.task_id, r.r#type, r.data))
    .fetch_all(&f.app.db)
    .await
    .unwrap();
    assert_eq!(
        events,
        [(
            Some(f.user.id.0),
            None,
            "challenge_created".into(),
            Some(json!({"name": "Fix websites"}))
        )]
    );
}

#[tokio::test]
async fn the_creator_can_upload_tasks() {
    let f = Fixture::new().await;
    let id = f.create_ok(new_challenge()).await["id"].as_i64().unwrap();
    let feature = json!({
        "type": "Feature", "id": "a", "properties": {},
        "geometry": {"type": "Point", "coordinates": [1, 2]},
    });
    let req = f
        .app
        .request(Method::PUT, &format!("/api/v3/challenges/{id}/tasks"))
        .header(header::CONTENT_TYPE, "application/x-ndjson")
        .bearer_auth(f.token.as_str())
        .body(feature.to_string());
    let res = send(req).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
}

#[tokio::test]
async fn names_needn_t_be_unique() {
    let f = Fixture::new().await;
    let a = f.create_ok(new_challenge()).await;
    let b = f.create_ok(new_challenge()).await;
    assert_ne!(a["id"], b["id"]);
}

#[tokio::test]
async fn works_with_a_session() {
    let f = Fixture::new().await;
    let cookie = format!("PLAY_SESSION={}", f.user.session_cookie(now_ms()));
    let req = f
        .app
        .request(Method::POST, "/api/v3/challenges")
        .header(header::COOKIE, cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&new_challenge());
    assert_eq!(send(req).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn needs_a_credential() {
    let f = Fixture::new().await;
    let req = f.app.request(Method::POST, "/api/v3/challenges");
    let res = send(req.json(&new_challenge())).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(f.challenge_count().await, 0);
}

#[tokio::test]
async fn a_token_needs_the_write_scope() {
    let f = Fixture::new().await;
    let (token, _) = f.app.credential(&f.user, "pat", &["challenges:read"]).await;
    let req = f.app.request(Method::POST, "/api/v3/challenges");
    let res = send(req.bearer_auth(token.as_str()).json(&new_challenge())).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert!(
        res.header("www-authenticate")
            .contains("insufficient_scope")
    );
    assert_eq!(f.challenge_count().await, 0);
}

#[tokio::test]
async fn rejects_invalid_settings() {
    let f = Fixture::new().await;
    let mut body = new_challenge();
    body["name"] = json!("ab");
    body["imagery"] = json!("http://tiles.example.com/{z}/{x}/{y}.png");
    let res = f.create(body).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let pointers: Vec<String> = res.json()["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["pointer"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(pointers, ["/name", "/imagery"]);

    let mut body = new_challenge();
    body["blurb"] = json!("dropped");
    assert_eq!(
        f.create(body).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(f.challenge_count().await, 0);
}

#[tokio::test]
async fn fails_without_a_home_project() {
    let f = Fixture::new().await;
    let fails = async || {
        let res = f.create(new_challenge()).await;
        assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(f.challenge_count().await, 0);
    };

    // a project with the home project's name, owned by someone else
    let other = f.app.user().await;
    sqlx::query!(
        "UPDATE projects SET owner_id = $2 WHERE id = $1",
        f.home.0,
        other.osm_id.0
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    fails().await;

    sqlx::query!(
        "UPDATE projects SET owner_id = $2, deleted = true WHERE id = $1",
        f.home.0,
        f.user.osm_id.0
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    fails().await;

    f.app
        .exec("DELETE FROM projects WHERE id = $1", f.home.0.into())
        .await;
    fails().await;
}
