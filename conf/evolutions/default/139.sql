# --- MapRoulette Scheme

# --- !Ups

-- API v3 does not require challenges to have unique names
DROP INDEX IF EXISTS idx_challenges_parent_id_name;;

# --- !Downs

CREATE UNIQUE INDEX IF NOT EXISTS idx_challenges_parent_id_name ON challenges (parent_id, lower(name))
  WHERE deleted = false OR deleted IS NULL;;
