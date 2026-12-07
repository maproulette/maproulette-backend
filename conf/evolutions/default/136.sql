# --- MapRoulette Scheme

# --- !Ups

-- Challenge events, which API v3 records when it changes a challenge. Like
-- tasks_uploaded, they have no task.
ALTER TABLE events
  DROP CONSTRAINT events_type,
  ADD CONSTRAINT events_type CHECK (type IN (
    'resolved', 'skipped', 'commented', 'released', 'reopened', 'closed', 'tasks_uploaded',
    'challenge_created', 'settings_changed', 'visibility_changed', 'paused', 'resumed',
    'archived'
  )),
  DROP CONSTRAINT events_task,
  ADD CONSTRAINT events_task CHECK (CASE
    WHEN type = 'commented' THEN true
    WHEN type IN ('resolved', 'skipped', 'released', 'reopened', 'closed') THEN task_id IS NOT NULL
    ELSE task_id IS NULL
  END);;

# --- !Downs

DELETE FROM events WHERE type IN (
  'challenge_created', 'settings_changed', 'visibility_changed', 'paused', 'resumed',
  'archived'
);;
ALTER TABLE events
  DROP CONSTRAINT events_type,
  ADD CONSTRAINT events_type CHECK (type IN (
    'resolved', 'skipped', 'commented', 'released', 'reopened', 'closed', 'tasks_uploaded'
  )),
  DROP CONSTRAINT events_task,
  ADD CONSTRAINT events_task CHECK (CASE type
    WHEN 'commented' THEN true
    WHEN 'tasks_uploaded' THEN task_id IS NULL
    ELSE task_id IS NOT NULL
  END);;
