CREATE INDEX IF NOT EXISTS idx_jobs_team_finished
  ON jobs(team_id, finished_at, template_id, status);
