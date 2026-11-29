DROP TRIGGER IF EXISTS jobs_status_insert;
DROP TRIGGER IF EXISTS jobs_status_update;
DROP TRIGGER IF EXISTS jobs_finished_at_insert;
DROP TRIGGER IF EXISTS jobs_finished_at_update;
DROP TRIGGER IF EXISTS jobs_terminal_status;
DROP TRIGGER IF EXISTS workflow_jobs_status_insert;
DROP TRIGGER IF EXISTS workflow_jobs_status_update;
DROP TRIGGER IF EXISTS workflow_jobs_finished_at_insert;
DROP TRIGGER IF EXISTS workflow_jobs_finished_at_update;
DROP TRIGGER IF EXISTS workflow_jobs_terminal_status;
DROP TRIGGER IF EXISTS workflow_nodes_phase_insert;
DROP TRIGGER IF EXISTS workflow_nodes_phase_update;
DROP TRIGGER IF EXISTS users_keep_an_admin_update;
DROP TRIGGER IF EXISTS users_keep_an_admin_delete;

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

UPDATE template_groups SET position = (
  SELECT ranked.rn FROM (
    SELECT id,
           ROW_NUMBER() OVER (PARTITION BY team_id ORDER BY position, name, id) - 1 AS rn
    FROM template_groups
  ) AS ranked
  WHERE ranked.id = template_groups.id
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_template_groups_team_position
  ON template_groups(team_id, position);

CREATE TRIGGER jobs_status_insert
BEFORE INSERT ON jobs
WHEN NEW.status NOT IN ('pending', 'running', 'successful', 'failed', 'canceled')
BEGIN
  SELECT RAISE(ABORT, 'jobs.status is not a known status');
END;

CREATE TRIGGER jobs_status_update
BEFORE UPDATE OF status ON jobs
WHEN NEW.status NOT IN ('pending', 'running', 'successful', 'failed', 'canceled')
BEGIN
  SELECT RAISE(ABORT, 'jobs.status is not a known status');
END;

CREATE TRIGGER jobs_finished_at_insert
BEFORE INSERT ON jobs
WHEN (NEW.status IN ('successful', 'failed', 'canceled')) <> (NEW.finished_at IS NOT NULL)
BEGIN
  SELECT RAISE(ABORT, 'jobs.finished_at must be set exactly for a terminal job');
END;

CREATE TRIGGER jobs_finished_at_update
BEFORE UPDATE OF status, finished_at ON jobs
WHEN (NEW.status IN ('successful', 'failed', 'canceled')) <> (NEW.finished_at IS NOT NULL)
BEGIN
  SELECT RAISE(ABORT, 'jobs.finished_at must be set exactly for a terminal job');
END;

CREATE TRIGGER jobs_terminal_status
BEFORE UPDATE OF status ON jobs
WHEN OLD.status IN ('successful', 'failed', 'canceled') AND NEW.status <> OLD.status
BEGIN
  SELECT RAISE(ABORT, 'a terminal job keeps its status');
END;

CREATE TRIGGER workflow_jobs_status_insert
BEFORE INSERT ON workflow_jobs
WHEN NEW.status NOT IN ('pending', 'running', 'successful', 'failed', 'canceled')
BEGIN
  SELECT RAISE(ABORT, 'workflow_jobs.status is not a known status');
END;

CREATE TRIGGER workflow_jobs_status_update
BEFORE UPDATE OF status ON workflow_jobs
WHEN NEW.status NOT IN ('pending', 'running', 'successful', 'failed', 'canceled')
BEGIN
  SELECT RAISE(ABORT, 'workflow_jobs.status is not a known status');
END;

CREATE TRIGGER workflow_jobs_finished_at_insert
BEFORE INSERT ON workflow_jobs
WHEN (NEW.status IN ('successful', 'failed', 'canceled')) <> (NEW.finished_at IS NOT NULL)
BEGIN
  SELECT RAISE(ABORT, 'workflow_jobs.finished_at must be set exactly for a terminal run');
END;

CREATE TRIGGER workflow_jobs_finished_at_update
BEFORE UPDATE OF status, finished_at ON workflow_jobs
WHEN (NEW.status IN ('successful', 'failed', 'canceled')) <> (NEW.finished_at IS NOT NULL)
BEGIN
  SELECT RAISE(ABORT, 'workflow_jobs.finished_at must be set exactly for a terminal run');
END;

CREATE TRIGGER workflow_jobs_terminal_status
BEFORE UPDATE OF status ON workflow_jobs
WHEN OLD.status IN ('successful', 'failed', 'canceled') AND NEW.status <> OLD.status
BEGIN
  SELECT RAISE(ABORT, 'a terminal workflow run keeps its status');
END;

CREATE TRIGGER workflow_nodes_phase_insert
BEFORE INSERT ON workflow_nodes
WHEN NEW.phase NOT IN ('pending', 'running', 'successful', 'failed', 'skipped')
BEGIN
  SELECT RAISE(ABORT, 'workflow_nodes.phase is not a known phase');
END;

CREATE TRIGGER workflow_nodes_phase_update
BEFORE UPDATE OF phase ON workflow_nodes
WHEN NEW.phase NOT IN ('pending', 'running', 'successful', 'failed', 'skipped')
BEGIN
  SELECT RAISE(ABORT, 'workflow_nodes.phase is not a known phase');
END;

CREATE TRIGGER users_keep_an_admin_update
BEFORE UPDATE OF is_admin, disabled ON users
WHEN OLD.is_admin = 1 AND OLD.disabled = 0
 AND (NEW.is_admin = 0 OR NEW.disabled = 1)
 AND NOT EXISTS (
   SELECT 1 FROM users
   WHERE id <> OLD.id AND is_admin = 1 AND disabled = 0
 )
BEGIN
  SELECT RAISE(ABORT, 'the last active administrator cannot be removed');
END;

CREATE TRIGGER users_keep_an_admin_delete
BEFORE DELETE ON users
WHEN OLD.is_admin = 1 AND OLD.disabled = 0
 AND NOT EXISTS (
   SELECT 1 FROM users
   WHERE id <> OLD.id AND is_admin = 1 AND disabled = 0
 )
BEGIN
  SELECT RAISE(ABORT, 'the last active administrator cannot be removed');
END;
