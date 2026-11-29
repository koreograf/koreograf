DROP INDEX IF EXISTS idx_jobs_team_finished;
CREATE INDEX IF NOT EXISTS idx_jobs_team_finished
  ON jobs(team_id, finished_at, template_id, status, started_at);
CREATE INDEX IF NOT EXISTS idx_jobs_team_started
  ON jobs(team_id, started_at);
CREATE INDEX IF NOT EXISTS idx_jobs_status
  ON jobs(status);
CREATE INDEX IF NOT EXISTS idx_workflow_jobs_team_status
  ON workflow_jobs(team_id, status);
