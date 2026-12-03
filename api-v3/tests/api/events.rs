use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use maproulette::model::{ChallengeId, ProjectId, TaskId};

use crate::utils::{TestApp, User};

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
