UPDATE jobs SET status = 'failed'
WHERE status NOT IN ('pending', 'running', 'successful', 'failed', 'canceled');
UPDATE jobs SET finished_at = COALESCE(started_at, created_at)
WHERE status IN ('successful', 'failed', 'canceled') AND finished_at IS NULL;
UPDATE jobs SET finished_at = NULL
WHERE status IN ('pending', 'running') AND finished_at IS NOT NULL;

UPDATE workflow_jobs SET status = 'failed'
WHERE status NOT IN ('pending', 'running', 'successful', 'failed', 'canceled');
UPDATE workflow_jobs SET finished_at = created_at
WHERE status IN ('successful', 'failed', 'canceled') AND finished_at IS NULL;
UPDATE workflow_jobs SET finished_at = NULL
WHERE status IN ('pending', 'running') AND finished_at IS NOT NULL;

UPDATE workflow_nodes SET phase = 'skipped'
WHERE phase NOT IN ('pending', 'running', 'successful', 'failed', 'skipped');

WITH ranked AS (
  SELECT id,
         (ROW_NUMBER() OVER (PARTITION BY team_id ORDER BY position, name, id) - 1)::integer AS rn
  FROM template_groups
)
UPDATE template_groups AS groups SET position = ranked.rn
FROM ranked WHERE groups.id = ranked.id;

ALTER TABLE template_groups
  ADD CONSTRAINT template_groups_team_position_key
  UNIQUE (team_id, position) DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE jobs
  ADD CONSTRAINT jobs_status_check
  CHECK (status IN ('pending', 'running', 'successful', 'failed', 'canceled'));
ALTER TABLE jobs
  ADD CONSTRAINT jobs_finished_at_check
  CHECK ((status IN ('successful', 'failed', 'canceled')) = (finished_at IS NOT NULL));

ALTER TABLE workflow_jobs
  ADD CONSTRAINT workflow_jobs_status_check
  CHECK (status IN ('pending', 'running', 'successful', 'failed', 'canceled'));
ALTER TABLE workflow_jobs
  ADD CONSTRAINT workflow_jobs_finished_at_check
  CHECK ((status IN ('successful', 'failed', 'canceled')) = (finished_at IS NOT NULL));

ALTER TABLE workflow_nodes
  ADD CONSTRAINT workflow_nodes_phase_check
  CHECK (phase IN ('pending', 'running', 'successful', 'failed', 'skipped'));

CREATE OR REPLACE FUNCTION jobs_keep_terminal_status() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.status IN ('successful', 'failed', 'canceled') AND NEW.status <> OLD.status THEN
    RAISE EXCEPTION 'a terminal job keeps its status';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER jobs_terminal_status
BEFORE UPDATE OF status ON jobs
FOR EACH ROW EXECUTE FUNCTION jobs_keep_terminal_status();

CREATE OR REPLACE FUNCTION workflow_jobs_keep_terminal_status() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.status IN ('successful', 'failed', 'canceled') AND NEW.status <> OLD.status THEN
    RAISE EXCEPTION 'a terminal workflow run keeps its status';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER workflow_jobs_terminal_status
BEFORE UPDATE OF status ON workflow_jobs
FOR EACH ROW EXECUTE FUNCTION workflow_jobs_keep_terminal_status();

CREATE OR REPLACE FUNCTION users_keep_an_admin() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    IF OLD.is_admin = 1 AND OLD.disabled = 0
       AND NOT EXISTS (
         SELECT 1 FROM users
         WHERE id <> OLD.id AND is_admin = 1 AND disabled = 0
       )
    THEN
      RAISE EXCEPTION 'the last active administrator cannot be removed';
    END IF;
    RETURN OLD;
  END IF;
  IF OLD.is_admin = 1 AND OLD.disabled = 0
     AND (NEW.is_admin = 0 OR NEW.disabled = 1)
     AND NOT EXISTS (
       SELECT 1 FROM users
       WHERE id <> OLD.id AND is_admin = 1 AND disabled = 0
     )
  THEN
    RAISE EXCEPTION 'the last active administrator cannot be removed';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER users_keep_an_admin
BEFORE UPDATE OF is_admin, disabled OR DELETE ON users
FOR EACH ROW EXECUTE FUNCTION users_keep_an_admin();
