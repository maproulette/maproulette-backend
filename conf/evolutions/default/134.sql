# --- MapRoulette Scheme

# --- !Ups

-- This table stores API v3's challenge and task activity feed. Challenge events
-- have a null task_id. There are no foreign keys (so events outlive challenges
-- and tasks even if they are deleted).
--
-- Until v3 writes task state itself, the triggers below populate this from v2's
-- various ledger tables.
CREATE TABLE IF NOT EXISTS events (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  xid           xid8 NOT NULL DEFAULT pg_current_xact_id(),
  at            timestamptz NOT NULL DEFAULT now(),
  challenge_id  integer NOT NULL,
  task_id       integer,
  user_id       integer,
  type          text NOT NULL,
  resolution    text,
  started_at    timestamptz,
  comment_id    integer,
  data          jsonb,
  source        text,
  source_id     integer,
  CONSTRAINT events_type CHECK (type IN (
    'resolved', 'skipped', 'commented', 'released', 'reopened', 'closed', 'tasks_uploaded'
  )),
  CONSTRAINT events_task CHECK (CASE type
    WHEN 'commented' THEN true
    WHEN 'tasks_uploaded' THEN task_id IS NULL
    ELSE task_id IS NOT NULL
  END),
  CONSTRAINT events_resolution CHECK ((type = 'resolved') = (resolution IS NOT NULL)),
  CONSTRAINT events_resolution_value CHECK (
    resolution IN ('fixed', 'not_an_issue', 'already_fixed', 'cant_complete')
  ),
  CONSTRAINT events_started_at CHECK (
    started_at IS NULL OR type IN ('resolved', 'skipped', 'released')
  ),
  CONSTRAINT events_comment CHECK ((type = 'commented') = (comment_id IS NOT NULL)),
  CONSTRAINT events_source CHECK (
    (source IS NULL) = (source_id IS NULL)
    AND source IN ('status_actions', 'task_comments', 'challenge_comments')
  )
);;

-- feed queries sort by (xid, id)
CREATE INDEX IF NOT EXISTS idx_events_xid_id ON events (xid, id);;
CREATE INDEX IF NOT EXISTS idx_events_challenge ON events (challenge_id, xid, id);;
CREATE INDEX IF NOT EXISTS idx_events_task ON events (task_id, xid, id) WHERE task_id IS NOT NULL;;
CREATE INDEX IF NOT EXISTS idx_events_user ON events (user_id, xid, id) WHERE user_id IS NOT NULL;;
-- lets the backfill skip rows the triggers already copied
CREATE UNIQUE INDEX IF NOT EXISTS idx_events_source ON events (source, source_id)
  WHERE source IS NOT NULL;;

-- Event type for a status_actions row, or NULL for no event. Rows that don't change
-- the status are dropped, except skips. 7 ("answered", from old survey challenges)
-- counts as fixed, and 8 ("validated") is ignored.
CREATE OR REPLACE FUNCTION status_action_event_type(old_status integer, status integer)
RETURNS text AS $$
  SELECT CASE
    WHEN status = 3 THEN 'skipped'
    WHEN old_status = status THEN NULL
    WHEN status IN (1, 2, 5, 6, 7) THEN 'resolved'
    WHEN status = 0 THEN 'reopened'
    WHEN status IN (4, 9) THEN 'closed'
  END
$$ LANGUAGE SQL IMMUTABLE;;

CREATE OR REPLACE FUNCTION status_resolution(status integer) RETURNS text AS $$
  SELECT CASE status
    WHEN 1 THEN 'fixed'
    WHEN 2 THEN 'not_an_issue'
    WHEN 5 THEN 'already_fixed'
    WHEN 6 THEN 'cant_complete'
    WHEN 7 THEN 'fixed'
  END
$$ LANGUAGE SQL IMMUTABLE;;

-- v2 uses OSM user ids. we convert these to the matching MR user ID (or null if
-- osm_user_id = -1, which means a deleted user).
CREATE OR REPLACE FUNCTION on_status_actions_inserted() RETURNS TRIGGER AS $$
BEGIN
  INSERT INTO events (at, challenge_id, task_id, user_id, type, resolution, started_at,
                      source, source_id)
  SELECT sa.created AT TIME ZONE 'UTC', sa.challenge_id, sa.task_id, u.id, e.type,
         CASE WHEN e.type = 'resolved' THEN status_resolution(sa.status) END,
         CASE WHEN e.type IN ('resolved', 'skipped') THEN sa.started_at AT TIME ZONE 'UTC' END,
         'status_actions', sa.id
  FROM new_rows sa
  CROSS JOIN LATERAL (SELECT status_action_event_type(sa.old_status, sa.status) AS type) e
  LEFT JOIN users u ON u.osm_id = sa.osm_user_id
  WHERE e.type IS NOT NULL
  ORDER BY sa.id;;
  RETURN NULL;;
END
$$ LANGUAGE plpgsql;;

CREATE OR REPLACE FUNCTION on_task_comments_inserted() RETURNS TRIGGER AS $$
BEGIN
  INSERT INTO events (at, challenge_id, task_id, user_id, type, comment_id, source, source_id)
  SELECT c.created AT TIME ZONE 'UTC', c.challenge_id, c.task_id, u.id, 'commented', c.id,
         'task_comments', c.id
  FROM new_rows c
  LEFT JOIN users u ON u.osm_id = c.osm_id
  ORDER BY c.id;;
  RETURN NULL;;
END
$$ LANGUAGE plpgsql;;

CREATE OR REPLACE FUNCTION on_challenge_comments_inserted() RETURNS TRIGGER AS $$
BEGIN
  INSERT INTO events (at, challenge_id, user_id, type, comment_id, source, source_id)
  SELECT c.created AT TIME ZONE 'UTC', c.challenge_id, u.id, 'commented', c.id,
         'challenge_comments', c.id
  FROM new_rows c
  LEFT JOIN users u ON u.osm_id = c.osm_id
  ORDER BY c.id;;
  RETURN NULL;;
END
$$ LANGUAGE plpgsql;;

CREATE OR REPLACE TRIGGER status_actions_events
  AFTER INSERT ON status_actions REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT EXECUTE FUNCTION on_status_actions_inserted();;

CREATE OR REPLACE TRIGGER task_comments_events
  AFTER INSERT ON task_comments REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT EXECUTE FUNCTION on_task_comments_inserted();;

CREATE OR REPLACE TRIGGER challenge_comments_events
  AFTER INSERT ON challenge_comments REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT EXECUTE FUNCTION on_challenge_comments_inserted();;

# --- !Downs

DROP TRIGGER IF EXISTS status_actions_events ON status_actions;;
DROP TRIGGER IF EXISTS task_comments_events ON task_comments;;
DROP TRIGGER IF EXISTS challenge_comments_events ON challenge_comments;;
DROP FUNCTION IF EXISTS on_status_actions_inserted();;
DROP FUNCTION IF EXISTS on_task_comments_inserted();;
DROP FUNCTION IF EXISTS on_challenge_comments_inserted();;
DROP FUNCTION IF EXISTS status_action_event_type(integer, integer);;
DROP FUNCTION IF EXISTS status_resolution(integer);;
DROP TABLE IF EXISTS events;;
