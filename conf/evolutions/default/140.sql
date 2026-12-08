# --- MapRoulette Scheme

# --- !Ups

-- A challenge's visibility no longer depends on its project. A challenge is
-- listed when it's enabled and neither it nor its project is deleted.
-- projects.enabled now only decides whether the project itself is listed.
--
-- Enabled challenges in a disabled project were hidden by the project alone.
-- This migration disables them so they don't become visible due to the code
-- changes described above.
--
-- A list of such projects is backed up in challenges_hidden_by_project so
-- we can undo this if needed.
CREATE TABLE IF NOT EXISTS challenges_hidden_by_project (
    challenge_id INTEGER PRIMARY KEY,
    enabled BOOLEAN NOT NULL
);;

INSERT INTO challenges_hidden_by_project (challenge_id, enabled)
SELECT c.id, c.enabled
FROM challenges c
INNER JOIN projects p ON p.id = c.parent_id
WHERE NOT coalesce(p.enabled, false)
  AND c.enabled
ON CONFLICT (challenge_id) DO NOTHING;;

-- disable triggers so challenge mtimes and tile dirty flags aren't updated by the migration
ALTER TABLE challenges DISABLE TRIGGER update_challenges_modified;;
ALTER TABLE challenges DISABLE TRIGGER mark_dirty_on_challenge_change_trigger;;

UPDATE challenges c SET enabled = false
FROM challenges_hidden_by_project h
WHERE c.id = h.challenge_id;;

ALTER TABLE challenges ENABLE TRIGGER mark_dirty_on_challenge_change_trigger;;
ALTER TABLE challenges ENABLE TRIGGER update_challenges_modified;;

-- The tile pyramid writers from evolution 127, without the projects.enabled
-- check. Keep them in sync with TileAggregateRepository.
CREATE OR REPLACE FUNCTION rebuild_leaf_cell(p_cx INTEGER, p_cy INTEGER) RETURNS VOID AS $$
DECLARE
    env geometry := tile_envelope_4326(15, p_cx, p_cy);;
BEGIN
    DELETE FROM tile_cells WHERE z = 11 AND cx = p_cx AND cy = p_cy;;

    INSERT INTO tile_cells (z, cx, cy, task_count, sum_lat, sum_lng)
    SELECT
        11, p_cx, p_cy,
        COUNT(*)::INTEGER,
        SUM(ST_Y(t.location)),
        SUM(ST_X(t.location))
    FROM tasks t
    INNER JOIN challenges c ON c.id = t.parent_id
    INNER JOIN projects   p ON p.id = c.parent_id
    WHERE t.location && env
      AND lng_to_tile_x(ST_X(t.location), 15) = p_cx
      AND lat_to_tile_y(ST_Y(t.location), 15) = p_cy
      AND NOT ST_IsEmpty(t.location)
      AND ST_X(t.location) BETWEEN -180 AND 180
      AND ST_Y(t.location) BETWEEN -85.05112878 AND 85.05112878
      AND t.status IN (0, 3, 6)
      AND t.archived = FALSE
      AND c.deleted = FALSE AND c.enabled = TRUE AND c.is_archived = FALSE
      AND c.paused = FALSE
      AND p.deleted = FALSE
    HAVING COUNT(*) > 0;;
END;;
$$ LANGUAGE plpgsql VOLATILE;;

CREATE OR REPLACE FUNCTION rebuild_all_tile_cells() RETURNS INTEGER AS $$
DECLARE
    i_z   INTEGER;;
    total INTEGER := 0;;
    n     INTEGER;;
BEGIN
    TRUNCATE tile_cells, tile_dirty_cells;;

    -- Leaf level (display z=11) straight from the base tables.
    INSERT INTO tile_cells (z, cx, cy, task_count, sum_lat, sum_lng)
    SELECT
        11,
        lng_to_tile_x(ST_X(t.location), 15),
        lat_to_tile_y(ST_Y(t.location), 15),
        COUNT(*)::INTEGER,
        SUM(ST_Y(t.location)),
        SUM(ST_X(t.location))
    FROM tasks t
    INNER JOIN challenges c ON c.id = t.parent_id
    INNER JOIN projects   p ON p.id = c.parent_id
    WHERE t.location IS NOT NULL
      AND NOT ST_IsEmpty(t.location)
      AND ST_X(t.location) BETWEEN -180 AND 180
      AND ST_Y(t.location) BETWEEN -85.05112878 AND 85.05112878
      AND t.status IN (0, 3, 6)
      AND t.archived = FALSE
      AND c.deleted = FALSE AND c.enabled = TRUE AND c.is_archived = FALSE
      AND c.paused = FALSE
      AND p.deleted = FALSE
    GROUP BY 2, 3;;
    GET DIAGNOSTICS n = ROW_COUNT;;
    total := total + n;;

    -- Roll up display z = 10 .. 0 by summation.
    FOR i_z IN REVERSE 10..0 LOOP
        INSERT INTO tile_cells (z, cx, cy, task_count, sum_lat, sum_lng)
        SELECT
            i_z, cx >> 1, cy >> 1,
            SUM(task_count)::INTEGER,
            SUM(sum_lat),
            SUM(sum_lng)
        FROM tile_cells
        WHERE z = i_z + 1
        GROUP BY cx >> 1, cy >> 1;;
        GET DIAGNOSTICS n = ROW_COUNT;;
        total := total + n;;
    END LOOP;;

    RETURN total;;
END;;
$$ LANGUAGE plpgsql VOLATILE;;

-- Only a project's deletion affects tiles now.
CREATE OR REPLACE FUNCTION mark_dirty_on_project_change() RETURNS TRIGGER AS $$
BEGIN
    IF OLD.deleted IS NOT DISTINCT FROM NEW.deleted THEN
        RETURN NEW;;
    END IF;;

    INSERT INTO tile_dirty_cells (cx, cy)
    SELECT DISTINCT
        lng_to_tile_x(ST_X(t.location), 15),
        lat_to_tile_y(ST_Y(t.location), 15)
    FROM tasks t
    INNER JOIN challenges c ON c.id = t.parent_id
    WHERE c.parent_id = NEW.id
      AND t.location IS NOT NULL
      AND NOT ST_IsEmpty(t.location)
      AND ST_X(t.location) BETWEEN -180 AND 180
      AND ST_Y(t.location) BETWEEN -85.05112878 AND 85.05112878
    ON CONFLICT (cx, cy) DO NOTHING;;

    RETURN NEW;;
END;;
$$ LANGUAGE plpgsql VOLATILE;;

DROP TRIGGER IF EXISTS mark_dirty_on_project_change_trigger ON projects;;
CREATE TRIGGER mark_dirty_on_project_change_trigger
    AFTER UPDATE OF deleted ON projects
    FOR EACH ROW EXECUTE PROCEDURE mark_dirty_on_project_change();;

# --- !Downs

DROP TRIGGER IF EXISTS mark_dirty_on_project_change_trigger ON projects;;
CREATE TRIGGER mark_dirty_on_project_change_trigger
    AFTER UPDATE OF deleted, enabled ON projects
    FOR EACH ROW EXECUTE PROCEDURE mark_dirty_on_project_change();;

CREATE OR REPLACE FUNCTION mark_dirty_on_project_change() RETURNS TRIGGER AS $$
BEGIN
    IF OLD.deleted IS NOT DISTINCT FROM NEW.deleted
       AND OLD.enabled IS NOT DISTINCT FROM NEW.enabled THEN
        RETURN NEW;;
    END IF;;

    INSERT INTO tile_dirty_cells (cx, cy)
    SELECT DISTINCT
        lng_to_tile_x(ST_X(t.location), 15),
        lat_to_tile_y(ST_Y(t.location), 15)
    FROM tasks t
    INNER JOIN challenges c ON c.id = t.parent_id
    WHERE c.parent_id = NEW.id
      AND t.location IS NOT NULL
      AND NOT ST_IsEmpty(t.location)
      AND ST_X(t.location) BETWEEN -180 AND 180
      AND ST_Y(t.location) BETWEEN -85.05112878 AND 85.05112878
    ON CONFLICT (cx, cy) DO NOTHING;;

    RETURN NEW;;
END;;
$$ LANGUAGE plpgsql VOLATILE;;

CREATE OR REPLACE FUNCTION rebuild_leaf_cell(p_cx INTEGER, p_cy INTEGER) RETURNS VOID AS $$
DECLARE
    env geometry := tile_envelope_4326(15, p_cx, p_cy);;
BEGIN
    DELETE FROM tile_cells WHERE z = 11 AND cx = p_cx AND cy = p_cy;;

    INSERT INTO tile_cells (z, cx, cy, task_count, sum_lat, sum_lng)
    SELECT
        11, p_cx, p_cy,
        COUNT(*)::INTEGER,
        SUM(ST_Y(t.location)),
        SUM(ST_X(t.location))
    FROM tasks t
    INNER JOIN challenges c ON c.id = t.parent_id
    INNER JOIN projects   p ON p.id = c.parent_id
    WHERE t.location && env
      AND lng_to_tile_x(ST_X(t.location), 15) = p_cx
      AND lat_to_tile_y(ST_Y(t.location), 15) = p_cy
      AND NOT ST_IsEmpty(t.location)
      AND ST_X(t.location) BETWEEN -180 AND 180
      AND ST_Y(t.location) BETWEEN -85.05112878 AND 85.05112878
      AND t.status IN (0, 3, 6)
      AND t.archived = FALSE
      AND c.deleted = FALSE AND c.enabled = TRUE AND c.is_archived = FALSE
      AND c.paused = FALSE
      AND p.deleted = FALSE AND p.enabled = TRUE
    HAVING COUNT(*) > 0;;
END;;
$$ LANGUAGE plpgsql VOLATILE;;

CREATE OR REPLACE FUNCTION rebuild_all_tile_cells() RETURNS INTEGER AS $$
DECLARE
    i_z   INTEGER;;
    total INTEGER := 0;;
    n     INTEGER;;
BEGIN
    TRUNCATE tile_cells, tile_dirty_cells;;

    -- Leaf level (display z=11) straight from the base tables.
    INSERT INTO tile_cells (z, cx, cy, task_count, sum_lat, sum_lng)
    SELECT
        11,
        lng_to_tile_x(ST_X(t.location), 15),
        lat_to_tile_y(ST_Y(t.location), 15),
        COUNT(*)::INTEGER,
        SUM(ST_Y(t.location)),
        SUM(ST_X(t.location))
    FROM tasks t
    INNER JOIN challenges c ON c.id = t.parent_id
    INNER JOIN projects   p ON p.id = c.parent_id
    WHERE t.location IS NOT NULL
      AND NOT ST_IsEmpty(t.location)
      AND ST_X(t.location) BETWEEN -180 AND 180
      AND ST_Y(t.location) BETWEEN -85.05112878 AND 85.05112878
      AND t.status IN (0, 3, 6)
      AND t.archived = FALSE
      AND c.deleted = FALSE AND c.enabled = TRUE AND c.is_archived = FALSE
      AND c.paused = FALSE
      AND p.deleted = FALSE AND p.enabled = TRUE
    GROUP BY 2, 3;;
    GET DIAGNOSTICS n = ROW_COUNT;;
    total := total + n;;

    -- Roll up display z = 10 .. 0 by summation.
    FOR i_z IN REVERSE 10..0 LOOP
        INSERT INTO tile_cells (z, cx, cy, task_count, sum_lat, sum_lng)
        SELECT
            i_z, cx >> 1, cy >> 1,
            SUM(task_count)::INTEGER,
            SUM(sum_lat),
            SUM(sum_lng)
        FROM tile_cells
        WHERE z = i_z + 1
        GROUP BY cx >> 1, cy >> 1;;
        GET DIAGNOSTICS n = ROW_COUNT;;
        total := total + n;;
    END LOOP;;

    RETURN total;;
END;;
$$ LANGUAGE plpgsql VOLATILE;;

ALTER TABLE challenges DISABLE TRIGGER update_challenges_modified;;
ALTER TABLE challenges DISABLE TRIGGER mark_dirty_on_challenge_change_trigger;;

UPDATE challenges c SET enabled = h.enabled
FROM challenges_hidden_by_project h
WHERE c.id = h.challenge_id;;

ALTER TABLE challenges ENABLE TRIGGER mark_dirty_on_challenge_change_trigger;;
ALTER TABLE challenges ENABLE TRIGGER update_challenges_modified;;

DROP TABLE IF EXISTS challenges_hidden_by_project;;
