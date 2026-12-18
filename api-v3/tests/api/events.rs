//! Tests for the `events` table and `GET /events`.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use maproulette::model::{ChallengeId, ProjectId, Role, TaskId, UserId};

use crate::utils::play::now_ms;
use crate::utils::{Grantee, Object, TestApp, TestResponse, User, send};

struct Fixture {
    app: TestApp,
    mapper: User,
    project: ProjectId,
    challenge: ChallengeId,
    task: TaskId,
}

impl Fixture {
    async fn new() -> Fixture {
        let app = TestApp::spawn().await;
        let mapper = app.user().await;
        let project = app.project().await;
        let challenge = app.challenge(project).await;
        let task = app.task(challenge).await;
        Fixture {
            app,
            mapper,
            project,
            challenge,
            task,
        }
    }
}

fn utc(s: &str) -> OffsetDateTime {
    OffsetDateTime::parse(s, &Rfc3339).unwrap()
}

#[tokio::test]
async fn copies_status_changes() {
    let f = Fixture::new().await;
    // (old status, new status, event type, resolution)
    let cases = [
        (0, 1, Some("resolved"), Some("fixed")),
        (0, 2, Some("resolved"), Some("not_an_issue")),
        (0, 5, Some("resolved"), Some("already_fixed")),
        (0, 6, Some("resolved"), Some("cant_complete")),
        (0, 7, Some("resolved"), Some("fixed")),
        (0, 3, Some("skipped"), None),
        (3, 3, Some("skipped"), None),
        (1, 0, Some("reopened"), None),
        (0, 4, Some("closed"), None),
        (0, 9, Some("closed"), None),
        (0, 0, None, None),
        (1, 1, None, None),
        (4, 4, None, None),
    ];
    let (olds, news): (Vec<i32>, Vec<i32>) = cases.iter().map(|c| (c.0, c.1)).unzip();
    sqlx::query!(
        "INSERT INTO status_actions \
           (osm_user_id, project_id, challenge_id, task_id, old_status, status) \
         SELECT $1, $2, $3, $4, o, s FROM unnest($5::int[], $6::int[]) AS u(o, s)",
        f.mapper.osm_id.0,
        f.project.0,
        f.challenge.0,
        f.task.0,
        &olds,
        &news,
    )
    .execute(&f.app.db)
    .await
    .unwrap();

    let mut got = sqlx::query!(
        r#"
        SELECT sa.old_status, sa.status, e.type AS "event_type?", e.resolution AS "resolution?"
        FROM status_actions sa
        LEFT JOIN events e ON e.source = 'status_actions' AND e.source_id = sa.id
        WHERE sa.task_id = $1
        "#,
        f.task.0,
    )
    .map(|r| (r.old_status, r.status, r.event_type, r.resolution))
    .fetch_all(&f.app.db)
    .await
    .unwrap();
    got.sort();
    let mut expected: Vec<_> = cases
        .iter()
        .map(|&(old, new, t, r)| (old, new, t.map(String::from), r.map(String::from)))
        .collect();
    expected.sort();
    assert_eq!(got, expected);
}

#[tokio::test]
async fn attributes_and_dates_status_changes() {
    let f = Fixture::new().await;
    // v2 sets osm_user_id = -1 when deleting a user
    sqlx::query!(
        "INSERT INTO status_actions \
           (osm_user_id, project_id, challenge_id, task_id, old_status, status, created, \
            started_at) \
         VALUES ($1, $2, $3, $4, 0, 1, '2026-01-02 03:04:05', '2026-01-02 03:00:00'), \
                (-1, $2, $3, $4, 1, 0, '2026-01-02 04:00:00', NULL)",
        f.mapper.osm_id.0,
        f.project.0,
        f.challenge.0,
        f.task.0,
    )
    .execute(&f.app.db)
    .await
    .unwrap();

    let events = sqlx::query!(
        "SELECT challenge_id, user_id, at, started_at FROM events WHERE task_id = $1 ORDER BY id",
        f.task.0,
    )
    .fetch_all(&f.app.db)
    .await
    .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].challenge_id, f.challenge.0);
    assert_eq!(events[0].user_id, Some(f.mapper.id.0));
    assert_eq!(events[0].at, utc("2026-01-02T03:04:05Z"));
    assert_eq!(events[0].started_at, Some(utc("2026-01-02T03:00:00Z")));
    assert_eq!(events[1].user_id, None);
    assert_eq!(events[1].at, utc("2026-01-02T04:00:00Z"));
}

#[tokio::test]
async fn copies_comments() {
    let f = Fixture::new().await;
    // v2's insert trigger fills in the task comment's challenge_id
    let task_comment = sqlx::query_scalar!(
        "INSERT INTO task_comments (osm_id, task_id, comment) VALUES ($1, $2, 'a') RETURNING id",
        f.mapper.osm_id.0,
        f.task.0,
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    let challenge_comment = sqlx::query_scalar!(
        "INSERT INTO challenge_comments (osm_id, challenge_id, project_id, comment) \
         VALUES ($1, $2, $3, 'b') RETURNING id",
        f.mapper.osm_id.0,
        f.challenge.0,
        f.project.0,
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();

    let events = sqlx::query!(
        "SELECT task_id, user_id, type, comment_id FROM events WHERE challenge_id = $1 \
         ORDER BY id",
        f.challenge.0,
    )
    .map(|r| (r.task_id, r.user_id, r.r#type, r.comment_id))
    .fetch_all(&f.app.db)
    .await
    .unwrap();
    let mapper = Some(f.mapper.id.0);
    assert_eq!(
        events,
        [
            (
                Some(f.task.0),
                mapper,
                "commented".into(),
                Some(task_comment)
            ),
            (None, mapper, "commented".into(), Some(challenge_comment)),
        ]
    );
}

#[tokio::test]
async fn events_carry_their_transactions_id() {
    let f = Fixture::new().await;
    let mut tx = f.app.db.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO status_actions \
           (osm_user_id, project_id, challenge_id, task_id, old_status, status) \
         VALUES ($1, $2, $3, $4, 0, 1), ($1, $2, $3, $4, 1, 0)",
        f.mapper.osm_id.0,
        f.project.0,
        f.challenge.0,
        f.task.0,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let same = sqlx::query_scalar!(
        r#"SELECT bool_and(xid = pg_current_xact_id()) AS "same!" FROM events WHERE task_id = $1"#,
        f.task.0,
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(same);
}

/// Waits until the feed's watermark has passed every event written so far. The watermark is
/// for the whole Postgres cluster, so other tests' transactions can hold it back for a while.
async fn settle(app: &TestApp) {
    let xid = sqlx::query_scalar!(r#"SELECT pg_current_xact_id()::text::bigint AS "xid!""#)
        .fetch_one(&app.db)
        .await
        .unwrap();
    for _ in 0..1500 {
        let passed = sqlx::query_scalar!(
            r#"SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint > $1 AS "passed!""#,
            xid
        )
        .fetch_one(&app.db)
        .await
        .unwrap();
        if passed {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the watermark didn't pass xid {xid}");
}

/// Reads the feed as `user`, or anonymously, once the watermark has passed every event.
async fn feed(app: &TestApp, user: Option<&User>, query: &str) -> TestResponse {
    settle(app).await;
    feed_now(app, user, query).await
}

/// Reads the feed without waiting for the watermark.
async fn feed_now(app: &TestApp, user: Option<&User>, query: &str) -> TestResponse {
    let req = app.request(Method::GET, &format!("/api/v3/events{query}"));
    let req = match user {
        Some(u) => req.header(
            "cookie",
            format!("PLAY_SESSION={}", u.session_cookie(now_ms())),
        ),
        None => req,
    };
    send(req).await
}

/// The feed's page as `user`, failing the test if the request fails.
async fn page(app: &TestApp, user: &User, query: &str) -> Value {
    poll(app, user, query).await.0
}

/// The feed's page as `user`, and the query string of the next page. Every page has one.
async fn poll(app: &TestApp, user: &User, query: &str) -> (Value, String) {
    let res = feed(app, Some(user), query).await;
    assert_eq!(res.status, StatusCode::OK, "{query}: {}", res.json());
    (res.json(), next_query(&res))
}

fn next_query(res: &TestResponse) -> String {
    let link = res
        .next_link()
        .expect("the feed always links to the next page");
    let query = link.strip_prefix("/api/v3/events").unwrap();
    assert!(query.starts_with('?'), "{link}");
    query.to_owned()
}

/// (challenge id, type) for each event on a page.
fn summary(page: &Value) -> Vec<(i64, String)> {
    page.as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["challenge_id"].as_i64().unwrap(),
                e["type"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Inserts an event directly
async fn event(app: &TestApp, task: TaskId, user: Option<UserId>, kind: &str) {
    sqlx::query!(
        "INSERT INTO events (challenge_id, task_id, user_id, type) \
         SELECT parent_id, id, $2, $3 FROM tasks WHERE id = $1",
        task.0,
        user.map(|u| u.0),
        kind,
    )
    .execute(&app.db)
    .await
    .unwrap();
}

#[tokio::test]
async fn shows_events_on_challenges_with_a_role() {
    let f = Fixture::new().await;
    let (a, ta) = (f.challenge, f.task);
    let other = f.app.project().await;
    let b = f.app.challenge(other).await;
    let tb = f.app.task(b).await;
    let manager = f.app.user().await;
    f.app
        .grant(
            Grantee::User(manager.id),
            Role::Read,
            Object::Project(f.project),
        )
        .await;
    let superuser = f.app.user().await;
    f.app.make_superuser(superuser.id).await;
    event(&f.app, ta, Some(f.mapper.id), "skipped").await;
    event(&f.app, tb, Some(f.mapper.id), "skipped").await;
    event(&f.app, tb, None, "closed").await;
    let skipped = |c: ChallengeId| (i64::from(c.0), "skipped".to_owned());

    // without a filter: the challenges where the caller has been granted a role
    assert_eq!(summary(&page(&f.app, &manager, "").await), [skipped(a)]);
    assert!(summary(&page(&f.app, &superuser, "").await).is_empty());
    assert!(summary(&page(&f.app, &f.mapper, "").await).is_empty());

    // named challenges and tasks need a role, which a superuser always has
    let a_only = format!("?challenge_id={a}");
    assert_eq!(
        summary(&page(&f.app, &manager, &a_only).await),
        [skipped(a)]
    );
    for query in [format!("?challenge_id={a},{b}"), format!("?task_id={tb}")] {
        let res = feed(&f.app, Some(&manager), &query).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{query}");
    }
    let b_only = format!("?challenge_id={b}");
    assert_eq!(summary(&page(&f.app, &superuser, &b_only).await).len(), 2);
    for query in ["?challenge_id=999999", "?task_id=999999"] {
        let res = feed(&f.app, Some(&manager), query).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{query}");
    }

    // events outlive their challenge
    f.app
        .exec(
            "UPDATE challenges SET deleted = true WHERE id = $1",
            a.0.into(),
        )
        .await;
    assert_eq!(
        summary(&page(&f.app, &manager, &a_only).await),
        [skipped(a)]
    );
    // and their task (v2 deleted tasks when rebuilding)
    f.app
        .exec("DELETE FROM tasks WHERE id = $1", ta.0.into())
        .await;
    assert_eq!(
        summary(&page(&f.app, &manager, &format!("?task_id={ta}")).await),
        [skipped(a)]
    );

    // users can read their own events anywhere
    assert_eq!(
        summary(&page(&f.app, &f.mapper, "?user_id=me").await),
        [skipped(a), skipped(b)]
    );
    let theirs = format!("?user_id={}", f.mapper.id);
    assert_eq!(
        summary(&page(&f.app, &manager, &theirs).await),
        [skipped(a)]
    );

    assert_eq!(
        feed(&f.app, None, "").await.status,
        StatusCode::UNAUTHORIZED
    );
    let (token, _) = f.app.credential(&manager, "pat", &["tasks:map"]).await;
    settle(&f.app).await;
    let req = f
        .app
        .request(Method::GET, "/api/v3/events")
        .bearer_auth(token.as_str());
    assert_eq!(send(req).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn describes_each_event() {
    let f = Fixture::new().await;
    let manager = f.app.user().await;
    f.app
        .grant(
            Grantee::User(manager.id),
            Role::Read,
            Object::Project(f.project),
        )
        .await;
    sqlx::query!(
        "INSERT INTO status_actions \
           (osm_user_id, project_id, challenge_id, task_id, old_status, status, started_at) \
         VALUES ($1, $2, $3, $4, 0, 6, '2026-01-02 03:00:00')",
        f.mapper.osm_id.0,
        f.project.0,
        f.challenge.0,
        f.task.0,
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO task_comments (osm_id, task_id, comment) VALUES ($1, $2, 'No imagery')",
        f.mapper.osm_id.0,
        f.task.0,
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    sqlx::query!(
        r#"INSERT INTO events (challenge_id, user_id, type, data)
           VALUES ($1, $2, 'tasks_uploaded', '{"created": 3, "updated": 2, "unchanged": 1,
                   "reopened": 0, "closed": 4, "open_tasks": 5}')"#,
        f.challenge.0,
        manager.id.0,
    )
    .execute(&f.app.db)
    .await
    .unwrap();

    let mut items = page(&f.app, &manager, "").await;
    for item in items.as_array_mut().unwrap() {
        assert!(item["id"].is_i64());
        assert!(item["at"].as_str().unwrap().ends_with('Z'));
        item["id"] = Value::Null;
        item["at"] = Value::Null;
    }
    let mapper = json!({"id": f.mapper.id.0, "osm_id": f.mapper.osm_id.0, "name": f.mapper.name});
    let resolved = json!({
        "id": null, "type": "resolved", "at": null,
        "challenge_id": f.challenge.0, "task_id": f.task.0, "user": mapper,
        "resolution": "cant_complete", "started_at": "2026-01-02T03:00:00Z",
    });
    let commented = json!({
        "id": null, "type": "commented", "at": null,
        "challenge_id": f.challenge.0, "task_id": f.task.0, "user": mapper,
        "comment": "No imagery",
    });
    let uploaded = json!({
        "id": null, "type": "tasks_uploaded", "at": null,
        "challenge_id": f.challenge.0, "task_id": null,
        "user": {"id": manager.id.0, "osm_id": manager.osm_id.0, "name": manager.name},
        "upload": {
            "created": 3, "updated": 2, "unchanged": 1, "reopened": 0, "closed": 4,
            "open_tasks": 5,
        },
    });
    assert_eq!(items, json!([resolved, commented, uploaded]));
}

#[tokio::test]
async fn describes_challenge_events() {
    let f = Fixture::new().await;
    let manager = f.app.user().await;
    f.app
        .grant(
            Grantee::User(manager.id),
            Role::Admin,
            Object::Project(f.project),
        )
        .await;
    let events = [
        ("challenge_created", Some(json!({"name": "Sidewalks"}))),
        (
            "settings_changed",
            Some(json!({"fields": ["name", "metadata"]})),
        ),
        ("visibility_changed", Some(json!({"visibility": "public"}))),
        ("paused", None),
        ("resumed", None),
        ("archived", None),
    ];
    for (kind, data) in events {
        sqlx::query!(
            "INSERT INTO events (challenge_id, user_id, type, data) VALUES ($1, $2, $3, $4)",
            f.challenge.0,
            manager.id.0,
            kind,
            data,
        )
        .execute(&f.app.db)
        .await
        .unwrap();
    }

    let items = page(&f.app, &manager, "").await;
    let details: Vec<Value> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            assert_eq!(item["challenge_id"], f.challenge.0);
            assert_eq!(item["task_id"], Value::Null);
            assert_eq!(item["user"]["id"], manager.id.0);
            let mut item = item.as_object().unwrap().clone();
            for key in ["id", "at", "challenge_id", "task_id", "user"] {
                item.remove(key);
            }
            Value::Object(item)
        })
        .collect();
    assert_eq!(
        details,
        [
            json!({"type": "challenge_created", "name": "Sidewalks"}),
            json!({"type": "settings_changed", "fields": ["name", "metadata"]}),
            json!({"type": "visibility_changed", "visibility": "public"}),
            json!({"type": "paused"}),
            json!({"type": "resumed"}),
            json!({"type": "archived"}),
        ]
    );
}

#[tokio::test]
async fn challenge_events_have_no_task() {
    let f = Fixture::new().await;
    let insert = |task: Option<TaskId>| {
        sqlx::query!(
            "INSERT INTO events (challenge_id, task_id, type) VALUES ($1, $2, 'paused')",
            f.challenge.0,
            task.map(|t| t.0),
        )
        .execute(&f.app.db)
    };
    insert(None).await.unwrap();
    let err = insert(Some(f.task)).await.unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().constraint(),
        Some("events_task")
    );
}

#[tokio::test]
async fn polls_from_a_link() {
    let f = Fixture::new().await;
    for kind in ["skipped", "closed", "reopened"] {
        event(&f.app, f.task, None, kind).await;
    }
    let me = &f.mapper;
    let types =
        |page: &Value| -> Vec<String> { summary(page).into_iter().map(|(_, t)| t).collect() };

    let (mine, mine_next) = poll(&f.app, me, "?user_id=me&limit=2").await;
    // nothing is by the mapper yet, but there's still a link to poll
    assert!(types(&mine).is_empty());

    let all = format!("?challenge_id={}", f.challenge);
    f.app.make_superuser(me.id).await;
    let (first, next) = poll(&f.app, me, &format!("{all}&limit=2")).await;
    assert_eq!(types(&first), ["skipped", "closed"]);
    let (second, next) = poll(&f.app, me, &next).await;
    assert_eq!(types(&second), ["reopened"]);
    // caught up
    let (third, next) = poll(&f.app, me, &next).await;
    assert!(types(&third).is_empty());

    // later events come after the cursor, and backfilled history sorts before everything else
    event(&f.app, f.task, None, "skipped").await;
    sqlx::query!(
        "INSERT INTO events (xid, challenge_id, task_id, type) VALUES ('0', $1, $2, 'closed')",
        f.challenge.0,
        f.task.0,
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    let fourth = page(&f.app, me, &next).await;
    assert_eq!(types(&fourth), ["skipped"]);
    let everything = page(&f.app, me, &all).await;
    assert_eq!(
        types(&everything),
        ["closed", "skipped", "closed", "reopened", "skipped"]
    );

    let only = page(&f.app, me, &format!("{all}&type=reopened,closed")).await;
    assert_eq!(types(&only), ["closed", "closed", "reopened"]);

    // an empty page's link moves up to the watermark, but not past anything that comes later
    event(&f.app, f.task, Some(me.id), "skipped").await;
    let later = page(&f.app, me, &mine_next).await;
    assert_eq!(types(&later), ["skipped"]);
}

#[tokio::test]
async fn starts_from_now() {
    let f = Fixture::new().await;
    let me = &f.mapper;
    f.app.make_superuser(me.id).await;
    let all = format!("?challenge_id={}", f.challenge);
    event(&f.app, f.task, None, "skipped").await;

    let (now, next) = poll(&f.app, me, &format!("{all}&cursor=now")).await;
    assert_eq!(summary(&now), []);
    assert!(!next.contains("cursor=now"), "{next}");
    event(&f.app, f.task, None, "closed").await;
    let later = page(&f.app, me, &next).await;
    assert_eq!(
        summary(&later),
        [(i64::from(f.challenge.0), "closed".to_owned())]
    );
}

#[tokio::test]
async fn holds_back_events_until_older_transactions_finish() {
    let f = Fixture::new().await;
    let me = &f.mapper;
    f.app.make_superuser(me.id).await;
    let all = format!("?challenge_id={}", f.challenge);

    // `older` takes an xid, then a newer transaction writes an event and commits first
    let mut older = f.app.db.begin().await.unwrap();
    sqlx::query!("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *older)
        .await
        .unwrap();
    event(&f.app, f.task, None, "skipped").await;

    // the newer event is held back while `older` could still write one that sorts before it
    let res = feed_now(&f.app, Some(me), &all).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(summary(&res.json()), []);
    let held_next = next_query(&res);

    sqlx::query!(
        "INSERT INTO events (challenge_id, task_id, type) VALUES ($1, $2, 'closed')",
        f.challenge.0,
        f.task.0,
    )
    .execute(&mut *older)
    .await
    .unwrap();
    older.commit().await.unwrap();

    // both arrive in transaction order, even when polling from the held page's link
    for query in [all.clone(), held_next] {
        let types: Vec<String> = summary(&page(&f.app, me, &query).await)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert_eq!(types, ["closed", "skipped"], "{query}");
    }
}

#[tokio::test]
async fn rejects_invalid_parameters() {
    let f = Fixture::new().await;
    let many: Vec<String> = (1..=101).map(|i| i.to_string()).collect();
    for (query, parameter) in [
        ("?type=answered".to_owned(), "type"),
        ("?challenge_id=".to_owned(), "challenge_id"),
        (format!("?challenge_id={}", many.join(",")), "challenge_id"),
        ("?user_id=you".to_owned(), "user_id"),
        ("?limit=1001".to_owned(), "limit"),
        ("?cursor=x".to_owned(), "cursor"),
    ] {
        let res = feed(&f.app, Some(&f.mapper), &query).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{query}");
        assert_eq!(res.json()["errors"][0]["parameter"], parameter, "{query}");
    }
}
