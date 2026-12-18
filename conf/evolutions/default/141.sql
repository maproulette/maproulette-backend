# --- MapRoulette Scheme

# --- !Ups

-- A spatial index over the tasks that count as "available" in the MVT tile
-- pyramid. Speeds up rebuilding tiles and reduces lock contention for writing
-- dirty tile bools when updating a challenge.
--
-- Production already has this index (built by hand with CONCURRENTLY, which
-- evolutions can't use), so IF NOT EXISTS makes this a no-op there.
CREATE INDEX IF NOT EXISTS idx_tasks_open_location ON tasks USING gist (location)
    WHERE status IN (0, 3, 6) AND archived = false;;

# --- !Downs

DROP INDEX IF EXISTS idx_tasks_open_location;;
