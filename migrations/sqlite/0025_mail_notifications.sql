ALTER TABLE templates ADD COLUMN notify_recipients TEXT NOT NULL DEFAULT '[]';
ALTER TABLE templates ADD COLUMN notify_events TEXT NOT NULL DEFAULT 'failed';
ALTER TABLE workflows ADD COLUMN notify_recipients TEXT NOT NULL DEFAULT '[]';
ALTER TABLE workflows ADD COLUMN notify_events TEXT NOT NULL DEFAULT 'failed';
CREATE TABLE IF NOT EXISTS mail_deliveries (
  id TEXT PRIMARY KEY,
  team_id TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL,
  target_id TEXT NOT NULL DEFAULT '',
  template_name TEXT NOT NULL DEFAULT '',
  recipients TEXT NOT NULL,
  status TEXT NOT NULL,
  error TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_mail_deliveries_created ON mail_deliveries(created_at);
CREATE INDEX IF NOT EXISTS idx_mail_deliveries_team ON mail_deliveries(team_id, created_at DESC, id DESC);
