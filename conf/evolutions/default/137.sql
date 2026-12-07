# --- MapRoulette Scheme

# --- !Ups

-- Challenges whose tasks don't all have the same priority. This reads every task,
-- so it runs before the ALTER TABLE below, to hold the lock on challenges briefly.
CREATE TEMPORARY TABLE prioritized_challenges AS
  SELECT parent_id AS id FROM tasks
  GROUP BY parent_id
  HAVING min(coalesce(priority, -1)) <> max(coalesce(priority, -1));;

-- API v3's challenge settings. v2 never writes these columns.
ALTER TABLE challenges
  -- an editor layer index id, or an https:// tile or WMS URL template
  ADD COLUMN IF NOT EXISTS imagery text,
  -- string values that clients store with the challenge, keyed by namespaced names
  ADD COLUMN IF NOT EXISTS metadata jsonb NOT NULL DEFAULT '{}',
  -- whether the challenge's tasks have priorities (otherwise they're stored as medium)
  ADD COLUMN IF NOT EXISTS prioritized boolean NOT NULL DEFAULT false;;

-- copying the settings forward isn't a change to the challenge
ALTER TABLE challenges DISABLE TRIGGER update_challenges_modified;;

-- default_basemap is 0 OSM, 1 OpenCycleMap, 2 Bing, 3 custom (custom_basemap) and
-- 4 identified (default_basemap_id). Identified ids that ELI has dropped become null,
-- and v4's style names become their ELI ids. Custom URLs lose JOSM's type prefixes
-- (tms:, tms[14,18]:, wms:) and get https.
UPDATE challenges SET imagery = CASE default_basemap
  WHEN 0 THEN 'MAPNIK'
  WHEN 1 THEN 'tf-cycle'
  WHEN 2 THEN 'Bing'
  WHEN 3 THEN (
    SELECT u FROM (
      SELECT regexp_replace(
        regexp_replace(btrim(custom_basemap), '^((tms|wms)(\[[^]]*\])?:)+', '', 'i'),
        '^http://', 'https://', 'i'
      ) AS u
    ) x
    WHERE u ILIKE 'https://_%'
  )
  WHEN 4 THEN CASE
    WHEN default_basemap_id IN ('MAPNIK', 'Bing', 'EsriWorldImagery', 'Mapbox',
      'EsriWorldImageryClarity', 'tf-cycle', 'King_WA_2021', 'OpenAerialMapMosaic')
      THEN default_basemap_id
    WHEN default_basemap_id = 'OSM Carto' THEN 'MAPNIK'
    WHEN default_basemap_id = 'Bing Aerial' THEN 'Bing'
    WHEN default_basemap_id = 'Esri World Imagery' THEN 'EsriWorldImagery'
    WHEN default_basemap_id = 'Esri World Imagery (Clarity)' THEN 'EsriWorldImageryClarity'
  END
END
WHERE default_basemap BETWEEN 0 AND 4;;

-- the Overpass query is kept as written, but blank values are left out
UPDATE challenges SET metadata = jsonb_strip_nulls(jsonb_build_object(
  'maproulette.org/overpass_query',
    CASE WHEN btrim(overpass_ql) <> '' THEN overpass_ql END,
  'maproulette.org/remote_geojson_url',
    CASE WHEN btrim(remote_geo_json) <> '' THEN btrim(remote_geo_json) END
))
WHERE btrim(overpass_ql) <> '' OR btrim(remote_geo_json) <> '';;

UPDATE challenges c SET prioritized = true FROM prioritized_challenges p WHERE c.id = p.id;;

ALTER TABLE challenges ENABLE TRIGGER update_challenges_modified;;

DROP TABLE prioritized_challenges;;

# --- !Downs

ALTER TABLE challenges
  DROP COLUMN IF EXISTS imagery,
  DROP COLUMN IF EXISTS metadata,
  DROP COLUMN IF EXISTS prioritized;;
