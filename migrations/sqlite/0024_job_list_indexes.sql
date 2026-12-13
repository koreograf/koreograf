DROP INDEX IF EXISTS idx_jobs_team_status;
CREATE INDEX IF NOT EXISTS idx_jobs_team_status
  ON jobs(team_id, status, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_jobs_team_tool
  ON jobs(team_id, tool, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_jobs_team_trigger
  ON jobs(team_id, trigger, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_jobs_team_template
  ON jobs(team_id, template_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_jobs_team_search
  ON jobs(team_id, created_at DESC, id DESC,
    (lower(name)||char(1)||lower(tool)||char(1)||lower(status)||char(1)||lower(trigger)),
    status, tool, trigger, template_id);
