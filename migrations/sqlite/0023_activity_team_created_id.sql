DROP INDEX IF EXISTS idx_activity_team_created;
CREATE INDEX IF NOT EXISTS idx_activity_team_created ON activity(team_id, created_at DESC, id DESC);
