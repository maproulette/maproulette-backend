# --- MapRoulette Scheme

# --- !Ups

-- The strongest role a user has been granted on each challenge they have one
-- on, through a grant on the challenge or its project, directly or through
-- a team. Roles are v2's grant ranks, where lower is stronger. A superuser's
-- grant isn't counted, because it's on project 0, which doesn't exist. v3 reads
-- roles only through this function.
--
-- Postgres inlines this into the calling query, so a filter like challenge_id = 123
-- is pushed down (this requires a single SELECT in LANGUAGE SQL STABLE). Without
-- inlining, each call would work out all of the user's roles on every challenge.
CREATE OR REPLACE FUNCTION challenge_roles(integer)
RETURNS TABLE (challenge_id integer, role integer) AS $$
  -- The teams the user belongs to, and their role in each. Grantee and object types are
  -- 0 project, 1 challenge, 5 user and 6 team. Member status 1 means invited, not joined.
  WITH team_roles AS (
    SELECT g.object_id AS team_id, min(g.role) AS role
    FROM grants g
    JOIN group_members m
      ON m.group_id = g.object_id AND m.member_type = 5 AND m.member_id = $1 AND m.status <> 1
    WHERE g.grantee_type = 5 AND g.grantee_id = $1 AND g.object_type = 6
    GROUP BY g.object_id
    HAVING min(g.role) <= 2
  ),
  project_roles AS (
    SELECT g.object_id AS project_id, g.role
    FROM grants g
    WHERE g.grantee_type = 5 AND g.grantee_id = $1 AND g.object_type = 0
    UNION ALL
    SELECT p.id, r.role FROM team_roles r JOIN projects p ON p.owner_team_id = r.team_id
    UNION ALL
    SELECT g.object_id, r.role
    FROM team_roles r
    JOIN grants g ON g.grantee_type = 6 AND g.grantee_id = r.team_id AND g.object_type = 0
  )
  SELECT challenge_id, min(role)::integer
  FROM (
    SELECT g.object_id AS challenge_id, g.role
    FROM grants g
    WHERE g.grantee_type = 5 AND g.grantee_id = $1 AND g.object_type = 1
    UNION ALL
    SELECT c.id, r.role FROM team_roles r JOIN challenges c ON c.owner_team_id = r.team_id
    UNION ALL
    SELECT g.object_id, r.role
    FROM team_roles r
    JOIN grants g ON g.grantee_type = 6 AND g.grantee_id = r.team_id AND g.object_type = 1
    UNION ALL
    SELECT c.id, r.role FROM project_roles r JOIN challenges c ON c.parent_id = r.project_id
  ) roles
  GROUP BY challenge_id
$$ LANGUAGE SQL STABLE;;

# --- !Downs

DROP FUNCTION IF EXISTS challenge_roles(integer);;
