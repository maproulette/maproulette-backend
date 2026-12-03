//! Tests for `GET /challenges/:id`.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use maproulette::model::{ChallengeId, ProjectId};

use crate::utils::{TestApp, User, send};

struct Fixture {
    app: TestApp,
    owner: User,
    project: ProjectId,
    challenge: ChallengeId,
}

impl Fixture {
    async fn new() -> Fixture {
        let app = TestApp::spawn().await;
        let owner = app.user().await;
        let project = app.project().await;
        let challenge = app.challenge(project).await;
        sqlx::query!(
            "UPDATE projects SET enabled = true, owner_id = $2 WHERE id = $1",
            project.0,
            owner.osm_id.0,
        )
        .execute(&app.db)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE challenges SET enabled = true, created = now() - interval '1 day' \
             WHERE id = $1",
            challenge.0,
        )
        .execute(&app.db)
        .await
        .unwrap();
        Fixture {
            app,
            owner,
            project,
            challenge,
        }
    }

    async fn get(&self) -> Value {
        let res = self
            .app
            .get(&format!("/api/v3/challenges/{}", self.challenge))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        res.json()
    }

    async fn status(&self) -> StatusCode {
        self.app
            .get(&format!("/api/v3/challenges/{}", self.challenge))
            .await
            .status
    }

    /// Runs an UPDATE of the challenge, with `$1` as its id.
    async fn update(&self, sql: &'static str) {
        self.app.exec(sql, self.challenge.0.into()).await;
    }
}

#[tokio::test]
async fn translates_v2s_challenge() {
    let f = Fixture::new().await;
    sqlx::query!(
        r#"
        UPDATE challenges SET
            name = 'Fix websites', description = 'About', instruction = '', difficulty = 3,
            checkin_comment = '#maproulette', checkin_source = NULL, info_link = '',
            cooperative_type = 1, last_task_refresh = '2026-11-01T00:00:00Z',
            bounding = ST_MakeEnvelope(-1, -2, 3, 4, 4326),
            completion_metrics = build_completion_metrics(14, 3, 2, 1, 1, 1, 1, 1, 1, 1, 2)
        WHERE id = $1
        "#,
        f.challenge.0,
    )
    .execute(&f.app.db)
    .await
    .unwrap();
    let mut c = f.get().await;
    for field in ["created_at", "modified_at"] {
        assert!(
            c[field].as_str().unwrap().ends_with('Z'),
            "{field}: {}",
            c[field]
        );
        c[field] = Value::Null;
    }
    assert_eq!(
        c,
        json!({
            "id": f.challenge.0,
            "name": "Fix websites",
            "description": "About",
            "instruction": null,
            "difficulty": "expert",
            "changeset_comment": "#maproulette",
            "changeset_source": null,
            "info_url": null,
            "visibility": "public",
            "paused": false,
            "archived": false,
            "complete": false,
            "stale": false,
            "owner": {"type": "user", "id": f.owner.id.0, "name": f.owner.name},
            // open = available + skipped, closed = deleted + disabled;
            // answered and validated count as fixed
            "counts": {
                "open": 4,
                "resolved": 7,
                "closed": 3,
                "by_resolution": {
                    "fixed": 4, "not_an_issue": 1, "already_fixed": 1, "cant_complete": 1,
                },
            },
            "bbox": [-1.0, -2.0, 3.0, 4.0],
            "cooperative": "tag_fix",
            "created_at": null,
            "modified_at": null,
            "tasks_refreshed_at": "2026-11-01T00:00:00Z",
        })
    );
}

#[tokio::test]
async fn anyone_can_read_unlisted_challenges() {
    let f = Fixture::new().await;
    f.update("UPDATE challenges SET enabled = false WHERE id = $1")
        .await;
    assert_eq!(f.get().await["visibility"], "unlisted");

    f.update("UPDATE challenges SET enabled = true WHERE id = $1")
        .await;
    f.app
        .exec(
            "UPDATE projects SET enabled = false WHERE id = $1",
            f.project.0.into(),
        )
        .await;
    assert_eq!(f.get().await["visibility"], "unlisted");
}

#[tokio::test]
async fn deleted_challenges_are_not_found() {
    let f = Fixture::new().await;
    f.update("UPDATE challenges SET deleted = true WHERE id = $1")
        .await;
    assert_eq!(f.status().await, StatusCode::NOT_FOUND);

    let f = Fixture::new().await;
    f.app
        .exec(
            "UPDATE projects SET deleted = true WHERE id = $1",
            f.project.0.into(),
        )
        .await;
    assert_eq!(f.status().await, StatusCode::NOT_FOUND);

    let res = f.app.get("/api/v3/challenges/999999").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn archives_by_v2s_stale_job_arent_archived() {
    let f = Fixture::new().await;
    f.update("UPDATE challenges SET is_archived = true WHERE id = $1")
        .await;
    assert_eq!(f.get().await["archived"], true);

    f.update("UPDATE challenges SET system_archived_at = now() WHERE id = $1")
        .await;
    assert_eq!(f.get().await["archived"], false);
}

#[tokio::test]
async fn complete_needs_tasks_and_none_open() {
    let f = Fixture::new().await;
    assert_eq!(f.get().await["complete"], false);

    // one fixed task
    f.update(
        "UPDATE challenges SET completion_metrics = \
         build_completion_metrics(1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0) WHERE id = $1",
    )
    .await;
    assert_eq!(f.get().await["complete"], true);

    f.update("UPDATE challenges SET is_archived = true WHERE id = $1")
        .await;
    assert_eq!(f.get().await["complete"], false);
}

#[tokio::test]
async fn stale_after_six_months_without_uploads_or_mapping() {
    let f = Fixture::new().await;
    f.update("UPDATE challenges SET created = now() - interval '7 months' WHERE id = $1")
        .await;
    assert_eq!(f.get().await["stale"], true);

    // an old upload doesn't count, a recent one does
    f.update("UPDATE challenges SET last_task_refresh = now() - interval '7 months' WHERE id = $1")
        .await;
    assert_eq!(f.get().await["stale"], true);
    f.update("UPDATE challenges SET last_task_refresh = now() WHERE id = $1")
        .await;
    assert_eq!(f.get().await["stale"], false);

    // so does a mapper's recent activity, but not other events
    f.update("UPDATE challenges SET last_task_refresh = now() - interval '7 months' WHERE id = $1")
        .await;
    f.update(
        "INSERT INTO events (challenge_id, type, data) \
         VALUES ($1, 'tasks_uploaded', '{}')",
    )
    .await;
    assert_eq!(f.get().await["stale"], true);
    let task = f.app.task(f.challenge).await;
    f.app
        .exec(
            "INSERT INTO events (challenge_id, task_id, type) \
             SELECT parent_id, id, 'skipped' FROM tasks WHERE id = $1",
            task.0.into(),
        )
        .await;
    assert_eq!(f.get().await["stale"], false);
}

#[tokio::test]
async fn archived_challenges_arent_stale() {
    let f = Fixture::new().await;
    f.update(
        "UPDATE challenges SET created = now() - interval '7 months', is_archived = true \
         WHERE id = $1",
    )
    .await;
    assert_eq!(f.get().await["stale"], false);
}

#[tokio::test]
async fn rejects_invalid_tokens() {
    let f = Fixture::new().await;
    let req = f
        .app
        .request(Method::GET, &format!("/api/v3/challenges/{}", f.challenge))
        .bearer_auth("mrt_not_a_real_token");
    assert_eq!(send(req).await.status, StatusCode::UNAUTHORIZED);
}
