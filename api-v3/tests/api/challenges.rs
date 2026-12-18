//! Tests for `GET /challenges/:id` and `GET /challenges`.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use maproulette::model::{ChallengeId, ProjectId, Role};

use crate::utils::play::now_ms;
use crate::utils::{Grantee, Object, TestApp, TestResponse, User, send};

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
            "UPDATE projects SET owner_id = $2 WHERE id = $1",
            project.0,
            owner.osm_id.0,
        )
        .execute(&app.db)
        .await
        .unwrap();
        app.exec(
            "UPDATE challenges SET enabled = true WHERE id = $1",
            challenge.0.into(),
        )
        .await;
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
            imagery = 'EsriWorldImagery',
            metadata = '{"maproulette.org/overpass_query": "nwr[shop]"}', prioritized = true,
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
            // a blank instruction from before v3
            "instruction": "",
            "difficulty": "expert",
            "changeset_comment": "#maproulette",
            "changeset_source": null,
            "info_url": null,
            "imagery": "EsriWorldImagery",
            "metadata": {"maproulette.org/overpass_query": "nwr[shop]"},
            "visibility": "public",
            "paused": false,
            "archived": false,
            "complete": false,
            "owner": {
                "type": "user",
                "id": f.owner.id.0,
                "osm_id": f.owner.osm_id.0,
                "name": f.owner.name,
            },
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
            "prioritized": true,
            "bbox": [-1.0, -2.0, 3.0, 4.0],
            "cooperative": "tag_fix",
            "created_at": null,
            "modified_at": null,
            "tasks_refreshed_at": "2026-11-01T00:00:00Z",
            "last_activity_at": null,
            "viewer": null,
        })
    );
}

#[tokio::test]
async fn anyone_can_read_unlisted_challenges() {
    let f = Fixture::new().await;
    f.update("UPDATE challenges SET enabled = false WHERE id = $1")
        .await;
    assert_eq!(f.get().await["visibility"], "unlisted");
}

#[tokio::test]
async fn projects_do_not_affect_visibility() {
    let f = Fixture::new().await;
    f.app
        .exec(
            "UPDATE projects SET enabled = false WHERE id = $1",
            f.project.0.into(),
        )
        .await;
    assert_eq!(f.get().await["visibility"], "public");

    f.app
        .exec(
            "UPDATE projects SET enabled = true WHERE id = $1",
            f.project.0.into(),
        )
        .await;
    f.update("UPDATE challenges SET enabled = false WHERE id = $1")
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
async fn last_activity_is_the_newest_mapper_event() {
    let f = Fixture::new().await;
    let task = f.app.task(f.challenge).await;
    let event = async |kind: &str, at: &str| {
        sqlx::query!(
            "INSERT INTO events (challenge_id, task_id, type, at, resolution, comment_id) \
             VALUES ($1, $2, $3, $4::text::timestamptz, \
                     CASE WHEN $3 = 'resolved' THEN 'fixed' END, \
                     CASE WHEN $3 = 'commented' THEN 1 END)",
            f.challenge.0,
            task.0,
            kind,
            at,
        )
        .execute(&f.app.db)
        .await
        .unwrap();
    };
    assert_eq!(f.get().await["last_activity_at"], Value::Null);

    event("skipped", "2026-01-01T00:00:00Z").await;
    event("resolved", "2026-02-01T00:00:00Z").await;
    assert_eq!(f.get().await["last_activity_at"], "2026-02-01T00:00:00Z");
    // closing and reopening are the author's doing, not a mapper's
    event("closed", "2026-03-01T00:00:00Z").await;
    event("reopened", "2026-03-01T00:00:00Z").await;
    assert_eq!(f.get().await["last_activity_at"], "2026-02-01T00:00:00Z");
    event("commented", "2026-04-01T00:00:00Z").await;
    assert_eq!(f.get().await["last_activity_at"], "2026-04-01T00:00:00Z");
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

/// How a list request authenticates.
enum Caller<'a> {
    Anonymous,
    Session(&'a User),
    Token(&'a str),
}

async fn list(app: &TestApp, caller: Caller<'_>, query: &str) -> TestResponse {
    let req = app.request(Method::GET, &format!("/api/v3/challenges{query}"));
    let req = match caller {
        Caller::Anonymous => req,
        Caller::Session(user) => req.header(
            "cookie",
            format!("PLAY_SESSION={}", user.session_cookie(now_ms())),
        ),
        Caller::Token(token) => req.bearer_auth(token),
    };
    send(req).await
}

/// The ids on one page of a list. Panics if the request fails.
async fn list_ids(app: &TestApp, caller: Caller<'_>, query: &str) -> Vec<i32> {
    let res = list(app, caller, query).await;
    assert_eq!(res.status, StatusCode::OK, "{query}: {}", res.json());
    ids(&res.json())
}

/// The query string of the list's next page.
fn next_query(res: &TestResponse) -> String {
    let link = res.next_link().unwrap();
    let query = link.strip_prefix("/api/v3/challenges").unwrap();
    assert!(query.starts_with('?'), "{link}");
    query.to_owned()
}

fn ids(page: &Value) -> Vec<i32> {
    page.as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_i64().unwrap() as i32)
        .collect()
}

/// A challenge in the project, enabled or not.
async fn challenge(app: &TestApp, project: ProjectId, enabled: bool) -> ChallengeId {
    let id = app.challenge(project).await;
    sqlx::query!(
        "UPDATE challenges SET enabled = $2 WHERE id = $1",
        id.0,
        enabled
    )
    .execute(&app.db)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn lists_public_challenges_and_unlisted_ones_with_a_role() {
    let app = TestApp::spawn().await;
    let project = app.project().await;
    let public = challenge(&app, project, true).await;
    let unlisted = challenge(&app, project, false).await;
    let deleted = challenge(&app, project, true).await;
    app.exec(
        "UPDATE challenges SET deleted = true WHERE id = $1",
        deleted.0.into(),
    )
    .await;
    // in a disabled project, which doesn't hide it
    let disabled = app.project().await;
    app.exec(
        "UPDATE projects SET enabled = false WHERE id = $1",
        disabled.0.into(),
    )
    .await;
    let also_public = challenge(&app, disabled, true).await;
    // enabled, but its project is deleted
    let gone = app.project().await;
    app.exec(
        "UPDATE projects SET deleted = true WHERE id = $1",
        gone.0.into(),
    )
    .await;
    challenge(&app, gone, true).await;

    let user = app.user().await;
    app.grant(
        Grantee::User(user.id),
        Role::Read,
        Object::Challenge(unlisted),
    )
    .await;
    let superuser = app.user().await;
    app.make_superuser(superuser.id).await;
    let (token, _) = app.credential(&user, "pat", &["challenges:write"]).await;

    let public_ids = [also_public.0, public.0];
    assert_eq!(list_ids(&app, Caller::Anonymous, "").await, public_ids);
    let all = [also_public.0, unlisted.0, public.0];
    assert_eq!(list_ids(&app, Caller::Session(&user), "").await, all);
    assert_eq!(list_ids(&app, Caller::Token(token.as_str()), "").await, all);
    assert_eq!(
        list_ids(&app, Caller::Session(&superuser), "").await,
        public_ids
    );
}

async fn viewer(app: &TestApp, caller: Caller<'_>, id: ChallengeId) -> Value {
    let res = list(app, caller, &format!("/{id}")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    res.json()["viewer"].clone()
}

#[tokio::test]
async fn viewer_has_the_callers_effective_role() {
    let app = TestApp::spawn().await;
    let project = app.project().await;
    let mine = challenge(&app, project, true).await;
    let other = challenge(&app, project, true).await;
    let user = app.user().await;
    app.grant(Grantee::User(user.id), Role::Write, Object::Challenge(mine))
        .await;
    let superuser = app.user().await;
    app.make_superuser(superuser.id).await;
    let (reader, _) = app.credential(&user, "pat", &["challenges:read"]).await;

    let write = json!({"role": "write"});
    assert_eq!(viewer(&app, Caller::Anonymous, mine).await, Value::Null);
    assert_eq!(viewer(&app, Caller::Session(&user), mine).await, write);
    assert_eq!(
        viewer(&app, Caller::Session(&user), other).await,
        json!({"role": null})
    );
    assert_eq!(
        viewer(&app, Caller::Token(reader.as_str()), mine).await,
        write
    );
    // superusers can act on every challenge, though `role=` lists only granted roles
    assert_eq!(
        viewer(&app, Caller::Session(&superuser), other).await,
        json!({"role": "admin"})
    );

    let viewers = |page: Value| -> Vec<Value> {
        page.as_array()
            .unwrap()
            .iter()
            .map(|c| c["viewer"].clone())
            .collect()
    };
    let page = list(&app, Caller::Session(&user), "").await.json();
    assert_eq!(viewers(page), [json!({"role": null}), write]);
    let page = list(&app, Caller::Anonymous, "").await.json();
    assert_eq!(viewers(page), [Value::Null, Value::Null]);
}

#[tokio::test]
async fn role_filter_counts_only_granted_roles() {
    let app = TestApp::spawn().await;
    let mine = app.project().await;
    let a = challenge(&app, mine, true).await;
    let b = challenge(&app, mine, false).await;
    let other = app.project().await;
    let c = challenge(&app, other, true).await;
    challenge(&app, other, true).await;

    let user = app.user().await;
    app.grant(Grantee::User(user.id), Role::Admin, Object::Project(mine))
        .await;
    app.grant(Grantee::User(user.id), Role::Read, Object::Challenge(c))
        .await;
    let superuser = app.user().await;
    app.make_superuser(superuser.id).await;

    let me = || Caller::Session(&user);
    assert_eq!(list_ids(&app, me(), "?role=admin").await, [b.0, a.0]);
    assert_eq!(list_ids(&app, me(), "?role=write").await, [b.0, a.0]);
    assert_eq!(list_ids(&app, me(), "?role=read").await, [c.0, b.0, a.0]);
    assert!(
        list_ids(&app, Caller::Session(&superuser), "?role=read")
            .await
            .is_empty()
    );
    let res = list(&app, Caller::Anonymous, "?role=read").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let res = list(&app, me(), "?role=owner").await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn filters_by_visibility_and_archiving() {
    let app = TestApp::spawn().await;
    let project = app.project().await;
    let public = challenge(&app, project, true).await;
    let unlisted = challenge(&app, project, false).await;
    let archived = challenge(&app, project, true).await;
    app.exec(
        "UPDATE challenges SET is_archived = true WHERE id = $1",
        archived.0.into(),
    )
    .await;
    let stale = challenge(&app, project, true).await;
    app.exec(
        "UPDATE challenges SET is_archived = true, system_archived_at = now() WHERE id = $1",
        stale.0.into(),
    )
    .await;
    let user = app.user().await;
    app.grant(Grantee::User(user.id), Role::Read, Object::Project(project))
        .await;

    let me = || Caller::Session(&user);
    assert_eq!(
        list_ids(&app, me(), "").await,
        [stale.0, archived.0, unlisted.0, public.0]
    );
    assert_eq!(
        list_ids(&app, me(), "?archived=false").await,
        [stale.0, unlisted.0, public.0]
    );
    assert_eq!(
        list_ids(&app, me(), "?visibility=public").await,
        [stale.0, archived.0, public.0]
    );
    assert_eq!(
        list_ids(&app, me(), "?visibility=unlisted").await,
        [unlisted.0]
    );
    assert_eq!(list_ids(&app, me(), "?archived=true").await, [archived.0]);
    assert_eq!(
        list_ids(&app, me(), "?archived=false&visibility=public").await,
        [stale.0, public.0]
    );
}

#[tokio::test]
async fn searches_names_word_by_word() {
    let app = TestApp::spawn().await;
    let project = app.project().await;
    let mut c = Vec::new();
    for (name, description) in [
        ("Roads", "Sidewalk gaps"),
        ("Fix sidewalks", ""),
        ("Sidewalk crossings", ""),
        ("Crossings", ""),
    ] {
        let id = challenge(&app, project, true).await;
        sqlx::query!(
            "UPDATE challenges SET name = $2, description = $3 WHERE id = $1",
            id.0,
            name,
            description,
        )
        .execute(&app.db)
        .await
        .unwrap();
        c.push(id.0);
    }
    let search = async |q: &str| list_ids(&app, Caller::Anonymous, &format!("?q={q}")).await;
    // descriptions aren't searched, and the whole word scores higher than part of one
    assert_eq!(search("SIDEWALK").await, [c[2], c[1]]);
    // words match in any order, and with typos
    assert_eq!(search("crossings%20sidewalk").await, [c[2]]);
    assert_eq!(search("sidewlk").await.len(), 2);
    // an exact name comes first, then names with every word
    assert_eq!(search("crossings").await, [c[3], c[2]]);
    // short words have to start a word
    assert_eq!(search("fi").await, [c[1]]);
    assert!(search("ix").await.is_empty());

    // paging continues through the ranking
    let res = list(&app, Caller::Anonymous, "?q=crossings&limit=1").await;
    assert_eq!(ids(&res.json()), [c[3]]);
    let res = list(&app, Caller::Anonymous, &next_query(&res)).await;
    assert_eq!(ids(&res.json()), [c[2]]);
    assert_eq!(res.next_link(), None);

    for q in ["", "%20%20"] {
        let res = list(&app, Caller::Anonymous, &format!("?q={q}")).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(res.json()["errors"][0]["parameter"], "q");
    }
}

#[tokio::test]
async fn pages_through_challenges() {
    let app = TestApp::spawn().await;
    let project = app.project().await;
    let mut expected = Vec::new();
    for _ in 0..5 {
        expected.push(challenge(&app, project, true).await.0);
    }
    expected.reverse();
    let mut seen = Vec::new();
    let mut query = "?limit=2".to_owned();
    loop {
        let res = list(&app, Caller::Anonymous, &query).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        seen.extend(ids(&res.json()));
        match res.next_link() {
            Some(_) => query = next_query(&res),
            None => break,
        }
    }
    assert_eq!(seen, expected);

    // items are the same as GET /challenges/:id returns
    let page = list(&app, Caller::Anonymous, "?limit=1").await.json();
    let one = app
        .get(&format!("/api/v3/challenges/{}", expected[0]))
        .await
        .json();
    assert_eq!(page[0], one);

    for (query, parameter) in [
        ("?limit=0", "limit"),
        ("?limit=101", "limit"),
        ("?cursor=nonsense", "cursor"),
        ("?sort=name", "sort"),
    ] {
        let res = list(&app, Caller::Anonymous, query).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{query}");
        assert_eq!(res.json()["errors"][0]["parameter"], parameter, "{query}");
    }
}

#[tokio::test]
async fn only_anonymous_reads_are_publicly_cacheable() {
    let f = Fixture::new().await;
    let vary = |res: &TestResponse| -> String {
        res.headers
            .get_all("vary")
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let path = format!("/{}", f.challenge);
    for query in [path.as_str(), ""] {
        let res = list(&f.app, Caller::Anonymous, query).await;
        assert_eq!(res.status, StatusCode::OK, "{query}");
        assert_eq!(res.header("cache-control"), "public, max-age=60", "{query}");
        assert!(vary(&res).contains("cookie, authorization"), "{query}");

        let res = list(&f.app, Caller::Session(&f.owner), query).await;
        assert_eq!(res.status, StatusCode::OK, "{query}");
        assert_eq!(res.header("cache-control"), "private, no-cache", "{query}");
        assert!(vary(&res).contains("cookie, authorization"), "{query}");
    }

    // errors aren't cacheable
    let res = list(&f.app, Caller::Anonymous, "/999999").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(res.headers.get("cache-control").is_none());
}
