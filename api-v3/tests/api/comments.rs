//! Tests for `GET /challenges/:id/comments` and `GET /tasks/:id/comments`.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use maproulette::model::{ChallengeId, ProjectId, Role, TaskId};

use crate::utils::{Grantee, Object, TestApp, User, send};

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
