# --- MapRoulette Scheme

# --- !Ups

-- Adds a completed_at column recording when the challenge was completed. It's kept
-- (not nulled) when an upload or reset reopens tasks, so null means the challenge
-- has never been completed before.
ALTER TABLE challenges ADD COLUMN IF NOT EXISTS completed_at timestamptz;;

-- Backfill completed_at for existing challenges

ALTER TABLE challenges DISABLE TRIGGER update_challenges_modified;;

-- For challenges with a "Challenge Completed" comment (which API v2 added
-- automatically), the completed_at time is the timestamp of that comment
-- (this ignores any later completions)
UPDATE challenges c SET completed_at = m.created AT TIME ZONE 'UTC'
FROM (
  SELECT challenge_id, min(created) AS created
  FROM challenge_comments
  WHERE comment = 'Challenge Completed'
  GROUP BY challenge_id
) m
WHERE c.id = m.challenge_id;;

-- For challenges that don't have the comment, figure our when their last task
-- was resolved and use that as the timestamp.
CREATE TEMPORARY TABLE last_mapped AS
  SELECT parent_id AS id, max(mapped_on) AS mapped_on FROM tasks GROUP BY parent_id;;

UPDATE challenges c SET completed_at = m.mapped_on AT TIME ZONE 'UTC'
FROM last_mapped m
WHERE c.id = m.id AND c.status = 5 AND c.completed_at IS NULL AND m.mapped_on IS NOT NULL;;

UPDATE challenges SET completed_at = modified AT TIME ZONE 'UTC'
WHERE status = 5 AND completed_at IS NULL;;

DROP TABLE last_mapped;;

ALTER TABLE challenges ENABLE TRIGGER update_challenges_modified;;

-- Drop the automated "Challenge Completed" comments and the corresponding events.
-- API v3 does not produce these comments, and API v2 now uses completed_at to
-- determine whether to award achievements and send notifications, instead of
-- checking for the presense of this comment.
DELETE FROM events
WHERE source = 'challenge_comments'
  AND source_id IN (SELECT id FROM challenge_comments WHERE comment = 'Challenge Completed');;

DELETE FROM challenge_comments WHERE comment = 'Challenge Completed';;

# --- !Downs

-- the deleted comments aren't restored
ALTER TABLE challenges DROP COLUMN IF EXISTS completed_at;;
