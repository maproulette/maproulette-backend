//! Tests for `GET` and `POST /challenges/:id/comments`, and `GET /tasks/:id/comments`.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

use maproulette::model::{ChallengeId, ProjectId, Role, TaskId, UserId};

use crate::utils::play::now_ms;
use crate::utils::{Grantee, ORIGIN, Object, TestApp, TestResponse, User, send};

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

    async fn challenge_comment(&self, osm_id: i32, comment: &str, created: &str) -> i32 {
        sqlx::query_scalar!(
            "INSERT INTO challenge_comments (osm_id, challenge_id, project_id, comment, created) \
             VALUES ($1, $2, $3, $4, $5::text::timestamp) RETURNING id",
            osm_id,
            self.challenge.0,
            self.project.0,
            comment,
            created,
        )
        .fetch_one(&self.app.db)
        .await
        .unwrap()
    }

    async fn task_comment(&self, task: TaskId, osm_id: i32, comment: &str, created: &str) -> i32 {
        // v2's insert trigger fills in the challenge and project
        sqlx::query_scalar!(
            "INSERT INTO task_comments (osm_id, task_id, comment, created) \
             VALUES ($1, $2, $3, $4::text::timestamp) RETURNING id",
            osm_id,
            task.0,
            comment,
            created,
        )
        .fetch_one(&self.app.db)
        .await
        .unwrap()
    }

    fn user(&self) -> Value {
        json!({"id": self.mapper.id.0, "osm_id": self.mapper.osm_id.0, "name": self.mapper.name})
    }
}

async fn get_ok(app: &TestApp, path: &str) -> Value {
    let res = app.get(path).await;
    assert_eq!(res.status, StatusCode::OK, "{path}: {}", res.json());
    res.json()
}

/// The text of every comment, following `next_cursor` to the end.
async fn all(app: &TestApp, path: &str, limit: u32) -> Vec<Value> {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut query = format!("{path}{sep}limit={limit}");
    let mut seen = Vec::new();
    loop {
        let page = get_ok(app, &query).await;
        let items = page["items"].as_array().unwrap();
        assert!(items.len() <= limit as usize);
        seen.extend(items.iter().map(|c| c["comment"].clone()));
        match page["next_cursor"].as_str() {
            Some(cursor) => query = format!("{path}{sep}limit={limit}&cursor={cursor}"),
            None => return seen,
        }
    }
}

#[tokio::test]
async fn reads_challenge_comments() {
    let f = Fixture::new().await;
    let id = f
        .challenge_comment(
            f.mapper.osm_id.0,
            "Imagery is old",
            "2026-01-02 03:04:05.123456",
        )
        .await;
    f.task_comment(
        f.task,
        f.mapper.osm_id.0,
        "not shown",
        "2026-01-01 00:00:00",
    )
    .await;

    let page = get_ok(
        &f.app,
        &format!("/api/v3/challenges/{}/comments", f.challenge),
    )
    .await;
    assert_eq!(
        page,
        json!({
            "items": [{
                "id": id,
                "task_id": null,
                "created_at": "2026-01-02T03:04:05.123456Z",
                "user": f.user(),
                "comment": "Imagery is old",
            }],
            "next_cursor": null,
        })
    );
}

#[tokio::test]
async fn reads_task_comments() {
    let f = Fixture::new().await;
    let other = f.app.task(f.challenge).await;
    let id = f
        .task_comment(
            f.task,
            f.mapper.osm_id.0,
            "No imagery",
            "2026-01-02 03:04:05",
        )
        .await;
    f.task_comment(
        other,
        f.mapper.osm_id.0,
        "other task",
        "2026-01-01 00:00:00",
    )
    .await;
    f.challenge_comment(f.mapper.osm_id.0, "on the challenge", "2026-01-01 00:00:00")
        .await;

    let page = get_ok(&f.app, &format!("/api/v3/tasks/{}/comments", f.task)).await;
    assert_eq!(
        page,
        json!({
            "items": [{
                "id": id,
                "task_id": f.task.0,
                "created_at": "2026-01-02T03:04:05Z",
                "user": f.user(),
                "comment": "No imagery",
            }],
            "next_cursor": null,
        })
    );
}

#[tokio::test]
async fn pages_through_challenge_and_task_comments_in_time_order() {
    let f = Fixture::new().await;
    let other = f.app.task(f.challenge).await;
    let osm_id = f.mapper.osm_id.0;
    // ids in the two tables overlap, and these ids aren't in time order
    f.task_comment(other, osm_id, "4", "2026-01-04 00:00:00")
        .await;
    f.challenge_comment(osm_id, "3", "2026-01-03 00:00:00")
        .await;
    f.task_comment(f.task, osm_id, "1", "2026-01-01 00:00:00")
        .await;
    f.challenge_comment(osm_id, "2", "2026-01-02 00:00:00")
        .await;
    // at the same moment, challenge comments come first
    f.task_comment(f.task, osm_id, "6", "2026-01-05 00:00:00")
        .await;
    f.challenge_comment(osm_id, "5", "2026-01-05 00:00:00")
        .await;
    f.task_comment(f.task, osm_id, "7", "2026-01-05 00:00:00")
        .await;

    let path = format!("/api/v3/challenges/{}/comments?tasks=true", f.challenge);
    let expected: Vec<Value> = (1..=7).map(|n| json!(n.to_string())).collect();
    for limit in [1, 2, 3, 100] {
        assert_eq!(all(&f.app, &path, limit).await, expected, "limit {limit}");
    }

    let path = format!("/api/v3/challenges/{}/comments", f.challenge);
    assert_eq!(all(&f.app, &path, 1).await, ["2", "3", "5"]);
    let path = format!("/api/v3/tasks/{}/comments", f.task);
    assert_eq!(all(&f.app, &path, 1).await, ["1", "6", "7"]);
}

#[tokio::test]
async fn erased_users_comments_have_no_user_or_text() {
    let f = Fixture::new().await;
    // what v2 does when it erases a user
    f.task_comment(f.task, -1, "*COMMENT DELETED*", "2026-01-01 00:00:00")
        .await;
    f.challenge_comment(
        f.mapper.osm_id.0,
        "*COMMENT DELETED*",
        "2026-01-01 00:00:00",
    )
    .await;

    let page = get_ok(
        &f.app,
        &format!("/api/v3/challenges/{}/comments?tasks=true", f.challenge),
    )
    .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["comment"], Value::Null);
    assert_eq!(items[0]["user"], f.user());
    assert_eq!(items[1]["comment"], Value::Null);
    assert_eq!(items[1]["user"], Value::Null);

    // and so does the feed
    f.app
        .grant(
            Grantee::User(f.mapper.id),
            Role::Read,
            Object::Project(f.project),
        )
        .await;
    let (token, _) = f
        .app
        .credential(&f.mapper, "pat", &["challenges:read"])
        .await;
    let path = format!("/api/v3/events?challenge_id={}", f.challenge);
    let res = send(
        f.app
            .request(Method::GET, &path)
            .bearer_auth(token.as_str()),
    )
    .await;
    let events = res.json()["items"].clone();
    assert_eq!(events.as_array().unwrap().len(), 2, "{events}");
    assert_eq!(events[0]["comment"], Value::Null);
    assert_eq!(events[1]["comment"], Value::Null);
}

#[tokio::test]
async fn deleted_and_missing_challenges_and_tasks_are_not_found() {
    let f = Fixture::new().await;
    let challenge = format!("/api/v3/challenges/{}/comments", f.challenge);
    let task = format!("/api/v3/tasks/{}/comments", f.task);
    get_ok(&f.app, &challenge).await;
    get_ok(&f.app, &task).await;

    f.app
        .exec(
            "UPDATE projects SET deleted = true WHERE id = $1",
            f.project.0.into(),
        )
        .await;
    for path in [&challenge, &task] {
        assert_eq!(
            f.app.get(path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    let f = Fixture::new().await;
    f.app
        .exec(
            "UPDATE challenges SET deleted = true WHERE id = $1",
            f.challenge.0.into(),
        )
        .await;
    for path in [
        format!("/api/v3/challenges/{}/comments", f.challenge),
        format!("/api/v3/tasks/{}/comments", f.task),
        "/api/v3/challenges/999999/comments".into(),
        "/api/v3/tasks/999999/comments".into(),
    ] {
        assert_eq!(
            f.app.get(&path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn rejects_invalid_query_parameters() {
    let f = Fixture::new().await;
    for (path, parameter) in [
        (
            format!("/api/v3/challenges/{}/comments?limit=0", f.challenge),
            "limit",
        ),
        (
            format!("/api/v3/challenges/{}/comments?limit=101", f.challenge),
            "limit",
        ),
        (
            format!(
                "/api/v3/challenges/{}/comments?cursor=nonsense",
                f.challenge
            ),
            "cursor",
        ),
        (
            format!("/api/v3/challenges/{}/comments?tasks=yes", f.challenge),
            "tasks",
        ),
        (
            format!("/api/v3/tasks/{}/comments?tasks=true", f.task),
            "tasks",
        ),
        (
            format!("/api/v3/tasks/{}/comments?cursor=WzFd", f.task),
            "cursor",
        ),
    ] {
        let res = f.app.get(&path).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        assert_eq!(res.json()["errors"][0]["parameter"], parameter, "{path}");
    }
}

#[tokio::test]
async fn anyone_can_read_and_anonymous_reads_are_cacheable() {
    let f = Fixture::new().await;
    let (token, _) = f
        .app
        .credential(&f.mapper, "pat", &["challenges:write"])
        .await;
    for path in [
        format!("/api/v3/challenges/{}/comments", f.challenge),
        format!("/api/v3/tasks/{}/comments", f.task),
    ] {
        let res = f.app.get(&path).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert_eq!(res.header("cache-control"), "public, max-age=60", "{path}");

        // no role needed, and a token needs no particular scope
        let res = send(
            f.app
                .request(Method::GET, &path)
                .bearer_auth(token.as_str()),
        )
        .await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert_eq!(res.header("cache-control"), "private, no-cache", "{path}");

        let res = send(
            f.app
                .request(Method::GET, &path)
                .bearer_auth("mrt_nonsense"),
        )
        .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{path}");
    }
}

async fn post(app: &TestApp, user: &User, challenge: ChallengeId, body: Value) -> TestResponse {
    let path = format!("/api/v3/challenges/{challenge}/comments");
    let cookie = format!("PLAY_SESSION={}", user.session_cookie(now_ms()));
    let req = app
        .request(Method::POST, &path)
        .header(header::COOKIE, cookie)
        .header(header::ORIGIN, ORIGIN);
    send(req.json(&body)).await
}

async fn post_ok(app: &TestApp, user: &User, challenge: ChallengeId, comment: &str) -> Value {
    let res = post(app, user, challenge, json!({"comment": comment})).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    res.json()
}

/// The users notified about comments on the challenge.
async fn notified(app: &TestApp, challenge: ChallengeId) -> Vec<UserId> {
    sqlx::query_scalar!(
        "SELECT user_id FROM user_notifications WHERE challenge_id = $1 ORDER BY user_id",
        challenge.0
    )
    .fetch_all(&app.db)
    .await
    .unwrap()
    .into_iter()
    .map(UserId)
    .collect()
}

#[tokio::test]
async fn posts_challenge_comments() {
    let f = Fixture::new().await;
    let created = post_ok(&f.app, &f.mapper, f.challenge, "  Imagery is old\n").await;
    assert!(created["id"].is_i64());
    assert!(created["created_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(created["task_id"], Value::Null);
    assert_eq!(created["user"], f.user());
    assert_eq!(created["comment"], "Imagery is old");

    let page = get_ok(
        &f.app,
        &format!("/api/v3/challenges/{}/comments", f.challenge),
    )
    .await;
    assert_eq!(page["items"], json!([created]));

    let events = sqlx::query!(
        "SELECT type, task_id, user_id, comment_id FROM events WHERE challenge_id = $1",
        f.challenge.0
    )
    .fetch_all(&f.app.db)
    .await
    .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].r#type, "commented");
    assert_eq!(events[0].task_id, None);
    assert_eq!(events[0].user_id, Some(f.mapper.id.0));
    assert_eq!(events[0].comment_id.map(i64::from), created["id"].as_i64());
}

#[tokio::test]
async fn notifies_the_challenges_admins_except_the_author() {
    let f = Fixture::new().await;
    let app = &f.app;
    let project_admin = app.user().await;
    let challenge_admin = app.user().await;
    let team_admin = app.user().await;
    let invited = app.user().await;
    let writer = app.user().await;
    let superuser = app.user().await;
    let author = app.user().await;
    let grants = [
        (&project_admin, Role::Admin, Object::Project(f.project)),
        (&author, Role::Admin, Object::Project(f.project)),
        (
            &challenge_admin,
            Role::Admin,
            Object::Challenge(f.challenge),
        ),
        (&writer, Role::Write, Object::Project(f.project)),
    ];
    for (user, role, object) in grants {
        app.grant(Grantee::User(user.id), role, object).await;
    }
    let team = app.team().await;
    app.grant(Grantee::Team(team), Role::Read, Object::Project(f.project))
        .await;
    for user in [&team_admin, &invited] {
        app.grant(Grantee::User(user.id), Role::Admin, Object::Team(team))
            .await;
    }
    app.add_member(team, team_admin.id).await;
    app.invite(team, invited.id).await;
    app.make_superuser(superuser.id).await;

    let comment = post_ok(app, &author, f.challenge, "Data refreshed").await;
    let mut expected = vec![project_admin.id, challenge_admin.id, team_admin.id];
    expected.sort_by_key(|u| u.0);
    assert_eq!(notified(app, f.challenge).await, expected);

    // in v2's shape, which v2 shows and emails
    let row = sqlx::query!(
        "SELECT notification_type, description, from_username, is_read, email_status, task_id, \
                project_id, target_id, extra \
         FROM user_notifications WHERE user_id = $1",
        project_admin.id.0
    )
    .fetch_one(&app.db)
    .await
    .unwrap();
    assert_eq!(row.notification_type, 14);
    assert_eq!(row.description, None);
    assert_eq!(row.from_username.as_deref(), Some(author.name.as_str()));
    assert_eq!(row.is_read, Some(false));
    assert_eq!(row.email_status, 2);
    assert_eq!(row.task_id, None);
    assert_eq!(row.project_id, None);
    assert_eq!(row.target_id.map(i64::from), comment["id"].as_i64());
    assert_eq!(row.extra.as_deref(), Some("Data refreshed"));
}

#[tokio::test]
async fn archived_and_paused_challenges_take_comments() {
    for sql in [
        "UPDATE challenges SET is_archived = true WHERE id = $1",
        "UPDATE challenges SET paused = true WHERE id = $1",
    ] {
        let f = Fixture::new().await;
        f.app.exec(sql, f.challenge.0.into()).await;
        post_ok(&f.app, &f.mapper, f.challenge, "Why?").await;
    }
}

#[tokio::test]
async fn rejects_invalid_comments() {
    let f = Fixture::new().await;
    let longest = "x".repeat(10_000);
    post_ok(&f.app, &f.mapper, f.challenge, &longest).await;

    let too_long = "\u{e9}".repeat(10_001);
    for (body, pointer) in [
        (json!({"comment": ""}), Some("/comment")),
        (json!({"comment": " \n\t "}), Some("/comment")),
        (json!({"comment": too_long}), Some("/comment")),
        (json!({}), None),
        (json!({"comment": "a", "task_id": 1}), None),
        (json!({"comment": 1}), None),
    ] {
        let res = post(&f.app, &f.mapper, f.challenge, body.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let error = &res.json()["errors"][0];
        assert_eq!(error["pointer"].as_str(), pointer, "{body}: {error}");
    }
    let comments = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM challenge_comments WHERE challenge_id = $1",
        f.challenge.0
    )
    .fetch_one(&f.app.db)
    .await
    .unwrap();
    assert_eq!(comments, 1);
}

#[tokio::test]
async fn posting_needs_a_session_and_a_readable_challenge() {
    let f = Fixture::new().await;
    let path = format!("/api/v3/challenges/{}/comments", f.challenge);
    let body = json!({"comment": "a"});

    let res = send(f.app.request(Method::POST, &path).json(&body)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let (token, _) = f
        .app
        .credential(&f.mapper, "pat", &["challenges:write"])
        .await;
    let req = f
        .app
        .request(Method::POST, &path)
        .bearer_auth(token.as_str());
    let res = send(req.json(&body)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // a session needs an allowed origin
    let cookie = format!("PLAY_SESSION={}", f.mapper.session_cookie(now_ms()));
    let req = f
        .app
        .request(Method::POST, &path)
        .header(header::COOKIE, cookie);
    let res = send(req.json(&body)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = post(&f.app, &f.mapper, ChallengeId(999_999), body.clone()).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    f.app
        .exec(
            "UPDATE challenges SET deleted = true WHERE id = $1",
            f.challenge.0.into(),
        )
        .await;
    let res = post(&f.app, &f.mapper, f.challenge, body).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}
