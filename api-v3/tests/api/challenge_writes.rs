//! Tests for `POST /challenges`, and `PATCH` and `DELETE /challenges/:id`.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

use maproulette::auth::token::Token;
use maproulette::model::{ChallengeId, ProjectId, Role};

use crate::utils::play::now_ms;
use crate::utils::{Grantee, ORIGIN, Object, TestApp, TestResponse, User, send};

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

    /// Creates a challenge with `new_challenge()`'s settings, and returns its id.
    async fn challenge(&self) -> ChallengeId {
        ChallengeId(
            self.create_ok(new_challenge()).await["id"]
                .as_i64()
                .unwrap() as i32,
        )
    }

    async fn patch_with(&self, token: &Token, id: ChallengeId, body: Value) -> TestResponse {
        let req = self
            .app
            .request(Method::PATCH, &format!("/api/v3/challenges/{id}"));
        send(req.bearer_auth(token.as_str()).json(&body)).await
    }

    async fn patch(&self, id: ChallengeId, body: Value) -> TestResponse {
        self.patch_with(&self.token, id, body).await
    }

    async fn patch_ok(&self, id: ChallengeId, body: Value) -> Value {
        let res = self.patch(id, body).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        res.json()
    }

    /// The challenge's events, other than `challenge_created`, as `(type, data)`.
    async fn delete_with(&self, token: &Token, id: ChallengeId) -> TestResponse {
        let req = self
            .app
            .request(Method::DELETE, &format!("/api/v3/challenges/{id}"));
        send(req.bearer_auth(token.as_str())).await
    }

    async fn delete(&self, id: ChallengeId) -> StatusCode {
        self.delete_with(&self.token, id).await.status
    }

    async fn events(&self, id: ChallengeId) -> Vec<(String, Option<Value>)> {
        sqlx::query!(
            "SELECT type, data FROM events \
             WHERE challenge_id = $1 AND type <> 'challenge_created' ORDER BY id",
            id.0
        )
        .map(|r| (r.r#type, r.data))
        .fetch_all(&self.app.db)
        .await
        .unwrap()
    }

    async fn challenge_count(&self) -> i64 {
        sqlx::query_scalar!("SELECT count(*) AS \"n!\" FROM challenges")
            .fetch_one(&self.app.db)
            .await
            .unwrap()
    }
}

/// The challenge as an anonymous read returns it: the same, but with no `viewer`.
fn as_anonymous(mut challenge: Value) -> Value {
    challenge["viewer"] = Value::Null;
    challenge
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
    assert_eq!(body["viewer"], json!({"role": "admin"}));

    let read = f.app.get(&format!("/api/v3/challenges/{id}")).await;
    assert_eq!(read.json(), as_anonymous(body));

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

#[tokio::test]
async fn patch_changes_settings_and_records_which() {
    let f = Fixture::new().await;
    let id = f
        .create_ok(json!({
            "name": "Fix websites",
            "description": "About",
            "instruction": "Check {{website}}",
            "difficulty": "normal",
            "changeset_comment": "#maproulette",
            "changeset_source": "survey",
            "metadata": {"a": "1", "b": "2"},
        }))
        .await["id"]
        .as_i64()
        .unwrap();
    let id = ChallengeId(id as i32);
    let body = f
        .patch_ok(
            id,
            json!({
                "name": " Fix shop websites ",
                "description": "About",
                "difficulty": "expert",
                "changeset_source": null,
                "imagery": "Bing",
                "metadata": {"a": null, "c": "3"},
            }),
        )
        .await;
    assert_eq!(body["name"], "Fix shop websites");
    assert_eq!(body["description"], "About");
    assert_eq!(body["difficulty"], "expert");
    assert_eq!(body["changeset_source"], Value::Null);
    assert_eq!(body["imagery"], "Bing");
    assert_eq!(body["metadata"], json!({"b": "2", "c": "3"}));
    assert_eq!(
        f.app.get(&format!("/api/v3/challenges/{id}")).await.json(),
        as_anonymous(body)
    );
    assert_eq!(
        f.events(id).await,
        [(
            "settings_changed".into(),
            Some(
                json!({"fields": ["name", "difficulty", "changeset_source", "imagery", "metadata"]})
            )
        )]
    );

    let row = sqlx::query!(
        "SELECT difficulty, checkin_source FROM challenges WHERE id = $1",
        id.0
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    assert_eq!(row.difficulty, Some(3));
    assert_eq!(row.checkin_source, None);
}

#[tokio::test]
async fn patch_without_changes_records_nothing() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let before = f.app.get(&format!("/api/v3/challenges/{id}")).await.json();
    assert_eq!(as_anonymous(f.patch_ok(id, json!({})).await), before);
    let same = json!({"name": "Fix websites", "difficulty": "normal", "info_url": "", "metadata": {"x": null}});
    assert_eq!(as_anonymous(f.patch_ok(id, same).await), before);
    assert_eq!(f.events(id).await, []);
}

#[tokio::test]
async fn patch_rejects_invalid_changes() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    for body in [
        json!({"name": null}),
        json!({"description": ""}),
        json!({"imagery": "http://tiles.example.com/{z}/{x}/{y}.png"}),
        json!({"metadata": null}),
        json!({"blurb": "dropped"}),
        json!({"visibility": null}),
        json!({"visibility": "private"}),
        json!({"paused": null}),
        json!({"archived": "yes"}),
    ] {
        let res = f.patch(id, body.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    assert_eq!(f.events(id).await, []);
}

#[tokio::test]
async fn metadata_limits_apply_when_metadata_changes() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let many: serde_json::Map<String, Value> =
        (0..50).map(|i| (format!("k{i}"), json!("v"))).collect();
    f.patch_ok(id, json!({"metadata": many})).await;
    let res = f.patch(id, json!({"metadata": {"one_more": "v"}})).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.json()["errors"][0]["pointer"], "/metadata");

    // a challenge that is already over the metadata size limit
    sqlx::query!(
        "UPDATE challenges SET metadata = jsonb_build_object('q', repeat('x', 70000)) \
         WHERE id = $1",
        id.0
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    f.patch_ok(id, json!({"name": "Renamed"})).await;
    let res = f.patch(id, json!({"metadata": {"other": "v"}})).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    f.patch_ok(id, json!({"metadata": {"q": "short"}})).await;
}

#[tokio::test]
async fn patch_needs_write_access() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let path = format!("/api/v3/challenges/{id}");
    let body = json!({"name": "Renamed"});

    let res = send(f.app.request(Method::PATCH, &path).json(&body)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let (read_only, _) = f.app.credential(&f.user, "pat", &["challenges:read"]).await;
    let res = f.patch_with(&read_only, id, body.clone()).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let other = f.app.user().await;
    let (token, _) = f.app.credential(&other, "pat", &["challenges:write"]).await;
    assert_eq!(
        f.patch_with(&token, id, body.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    f.app
        .grant(Grantee::User(other.id), Role::Read, Object::Challenge(id))
        .await;
    assert_eq!(
        f.patch_with(&token, id, body.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    f.app
        .grant(Grantee::User(other.id), Role::Write, Object::Challenge(id))
        .await;
    assert_eq!(
        f.patch_with(&token, id, body.clone()).await.status,
        StatusCode::OK
    );
    assert_eq!(f.events(id).await.len(), 1);
}

#[tokio::test]
async fn patch_of_a_missing_challenge_is_a_404() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let body = json!({"name": "Renamed"});
    assert_eq!(
        f.patch(ChallengeId(id.0 + 1000), body.clone()).await.status,
        StatusCode::NOT_FOUND
    );
    f.app
        .exec(
            "UPDATE challenges SET deleted = true WHERE id = $1",
            id.0.into(),
        )
        .await;
    assert_eq!(f.patch(id, body).await.status, StatusCode::NOT_FOUND);
}

/// The type of each of the challenge's events, other than `challenge_created`.
async fn event_types(f: &Fixture, id: ChallengeId) -> Vec<String> {
    f.events(id).await.into_iter().map(|(t, _)| t).collect()
}

/// v2's `enabled` for each challenge, and for the project.
async fn enabled(f: &Fixture, challenges: &[ChallengeId]) -> (Vec<Option<bool>>, Option<bool>) {
    let ids: Vec<i32> = challenges.iter().map(|c| c.0).collect();
    let challenges = sqlx::query_scalar!(
        "SELECT enabled FROM challenges c \
         JOIN unnest($1::int[]) WITH ORDINALITY AS i(id, n) ON i.id = c.id ORDER BY i.n",
        &ids
    )
    .fetch_all(&f.app.db)
    .await
    .unwrap();
    let project = sqlx::query_scalar!("SELECT enabled FROM projects WHERE id = $1", f.home.0)
        .fetch_one(&f.app.db)
        .await
        .unwrap();
    (challenges, project)
}

#[tokio::test]
async fn patch_changes_visibility_and_pausing() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let body = f.patch_ok(id, json!({"visibility": "public"})).await;
    assert_eq!(body["visibility"], "public");
    let body = f.patch_ok(id, json!({"paused": true})).await;
    assert_eq!(body["paused"], true);
    f.patch_ok(id, json!({"paused": false})).await;
    let body = f.patch_ok(id, json!({"visibility": "unlisted"})).await;
    assert_eq!(body["visibility"], "unlisted");
    assert_eq!(enabled(&f, &[id]).await, (vec![Some(false)], Some(false)));
    assert_eq!(
        f.events(id).await,
        [
            (
                "visibility_changed".into(),
                Some(json!({"visibility": "public"}))
            ),
            ("paused".into(), None),
            ("resumed".into(), None),
            (
                "visibility_changed".into(),
                Some(json!({"visibility": "unlisted"}))
            ),
        ]
    );
}

#[tokio::test]
async fn visibility_leaves_the_project_alone() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let other = f.challenge().await;
    f.patch_ok(id, json!({"visibility": "public"})).await;
    // the home project stays disabled, and only the challenge changes
    assert_eq!(
        enabled(&f, &[id, other]).await,
        (vec![Some(true), Some(false)], Some(false))
    );
    assert_eq!(event_types(&f, other).await, Vec::<String>::new());
}

#[tokio::test]
async fn one_request_records_an_event_for_each_kind_of_change() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let body = json!({"name": "Renamed", "visibility": "public", "paused": true, "archived": true});
    f.patch_ok(id, body).await;
    assert_eq!(
        event_types(&f, id).await,
        [
            "settings_changed",
            "visibility_changed",
            "paused",
            "archived"
        ]
    );
}

#[tokio::test]
async fn archiving_is_final() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let body = f
        .patch_ok(id, json!({"archived": true, "name": "Done with this"}))
        .await;
    assert_eq!(body["archived"], true);
    assert_eq!(body["name"], "Done with this");
    let row = sqlx::query!(
        "SELECT is_archived, system_archived_at FROM challenges WHERE id = $1",
        id.0
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    assert_eq!(
        (row.is_archived, row.system_archived_at),
        (Some(true), None)
    );

    for change in [
        json!({"archived": false}),
        json!({"name": "Renamed"}),
        json!({"paused": true}),
        json!({"visibility": "public"}),
        json!({"metadata": {"a": "1"}}),
    ] {
        let res = f.patch(id, change.clone()).await;
        assert_eq!(res.status, StatusCode::CONFLICT, "{change}");
    }
    // nothing to change
    f.patch_ok(id, json!({})).await;
    f.patch_ok(
        id,
        json!({"archived": true, "name": "Done with this", "visibility": "unlisted"}),
    )
    .await;
    assert_eq!(event_types(&f, id).await, ["settings_changed", "archived"]);
}

#[tokio::test]
async fn archiving_needs_admin_access() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let other = f.app.user().await;
    let (token, _) = f.app.credential(&other, "pat", &["challenges:write"]).await;
    f.app
        .grant(Grantee::User(other.id), Role::Write, Object::Challenge(id))
        .await;
    let res = f
        .patch_with(
            &token,
            id,
            json!({"archived": true, "name": "Done with this"}),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    // the rest of the request isn't applied either
    assert_eq!(f.patch_ok(id, json!({})).await["name"], "Fix websites");
    // writers can still send the current value
    let res = f
        .patch_with(&token, id, json!({"archived": false, "paused": true}))
        .await;
    assert_eq!(res.status, StatusCode::OK);

    f.app
        .grant(Grantee::User(other.id), Role::Admin, Object::Challenge(id))
        .await;
    let res = f.patch_with(&token, id, json!({"archived": true})).await;
    assert_eq!(res.status, StatusCode::OK);
}

#[tokio::test]
async fn an_archive_by_v2s_stale_job_doesn_t_count() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    f.app
        .exec(
            "UPDATE challenges SET is_archived = true, system_archived_at = now() WHERE id = $1",
            id.0.into(),
        )
        .await;
    let body = f.patch_ok(id, json!({"name": "Still going"})).await;
    assert_eq!(body["archived"], false);
    f.patch_ok(id, json!({"archived": true})).await;
    let archived_at = sqlx::query_scalar!(
        "SELECT system_archived_at FROM challenges WHERE id = $1",
        id.0
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    assert_eq!(archived_at, None);
    assert_eq!(
        f.patch(id, json!({"name": "Renamed"})).await.status,
        StatusCode::CONFLICT
    );
}

/// How many rows each table has that refer to the challenge or its tasks.
async fn references(f: &Fixture, id: ChallengeId) -> [i64; 5] {
    let r = sqlx::query!(
        r#"
        SELECT
            (SELECT count(*) FROM challenges WHERE id = $1) AS "challenges!",
            (SELECT count(*) FROM tasks WHERE parent_id = $1) AS "tasks!",
            (SELECT count(*) FROM events WHERE challenge_id = $1) AS "events!",
            (SELECT count(*) FROM grants WHERE object_type = 1 AND object_id = $1) AS "grants!",
            (SELECT count(*) FROM locked
             WHERE item_type = 2 AND item_id IN (SELECT id FROM tasks WHERE parent_id = $1))
                AS "locks!"
        "#,
        id.0
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    [r.challenges, r.tasks, r.events, r.grants, r.locks]
}

#[tokio::test]
async fn deletes_an_unworked_challenge_and_what_refers_to_it() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let other = f.challenge().await;
    f.patch_ok(id, json!({"name": "Oops", "visibility": "public"}))
        .await;
    let task = f.app.task(id).await;
    let mapper = f.app.user().await;
    f.app
        .grant(Grantee::User(mapper.id), Role::Write, Object::Challenge(id))
        .await;
    // a v2 lock, which a mapper can hold without working on the task
    sqlx::query!(
        "INSERT INTO locked (item_type, item_id, user_id) VALUES (2, $1, $2)",
        task.0,
        mapper.id.0
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    assert_eq!(references(&f, id).await, [1, 1, 3, 1, 1]);

    assert_eq!(f.delete(id).await, StatusCode::NO_CONTENT);
    assert_eq!(references(&f, id).await, [0; 5]);
    let path = format!("/api/v3/challenges/{id}");
    assert_eq!(f.app.get(&path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(f.delete(id).await, StatusCode::NOT_FOUND);
    assert_eq!(references(&f, other).await, [1, 0, 1, 0, 0]);
}

#[tokio::test]
async fn a_worked_challenge_can_t_be_deleted() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let task = f.app.task(id).await;
    for (task, kind, resolution, comment) in [
        (Some(task), "resolved", Some("fixed"), None),
        (Some(task), "skipped", None, None),
        (Some(task), "commented", None, Some(1)),
        (None, "commented", None, Some(1)),
    ] {
        let event = sqlx::query_scalar!(
            "INSERT INTO events (challenge_id, task_id, type, resolution, comment_id) \
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
            id.0,
            task.map(|t| t.0),
            kind,
            resolution,
            comment,
        )
        .fetch_one(&f.app.db)
        .await
        .unwrap();
        let res = f.delete(id).await;
        f.app.exec("DELETE FROM events WHERE id = $1", event).await;
        assert_eq!(res, StatusCode::CONFLICT, "{kind} on {task:?}");
    }
    assert_eq!(references(&f, id).await[..2], [1, 1]);
}

#[tokio::test]
async fn an_archived_challenge_can_be_deleted() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    f.patch_ok(id, json!({"archived": true})).await;
    assert_eq!(f.delete(id).await, StatusCode::NO_CONTENT);
    assert_eq!(references(&f, id).await, [0; 5]);
}

#[tokio::test]
async fn delete_needs_admin_access() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    let path = format!("/api/v3/challenges/{id}");

    let res = send(f.app.request(Method::DELETE, &path)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let (read_only, _) = f.app.credential(&f.user, "pat", &["challenges:read"]).await;
    let res = f.delete_with(&read_only, id).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let other = f.app.user().await;
    let (token, _) = f.app.credential(&other, "pat", &["challenges:write"]).await;
    f.app
        .grant(Grantee::User(other.id), Role::Write, Object::Challenge(id))
        .await;
    let res = f.delete_with(&token, id).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    f.app
        .grant(Grantee::User(other.id), Role::Admin, Object::Challenge(id))
        .await;
    let res = f.delete_with(&token, id).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn delete_of_a_missing_challenge_is_a_404() {
    let f = Fixture::new().await;
    let id = f.challenge().await;
    assert_eq!(
        f.delete(ChallengeId(id.0 + 1000)).await,
        StatusCode::NOT_FOUND
    );
    f.app
        .exec(
            "UPDATE challenges SET deleted = true WHERE id = $1",
            id.0.into(),
        )
        .await;
    assert_eq!(f.delete(id).await, StatusCode::NOT_FOUND);
}
