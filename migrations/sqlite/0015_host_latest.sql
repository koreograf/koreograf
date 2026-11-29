CREATE TABLE IF NOT EXISTS host_latest (
  team_id TEXT NOT NULL,
  inventory_id TEXT NOT NULL,
  host TEXT NOT NULL,
  result TEXT NOT NULL,
  ts TEXT NOT NULL,
  PRIMARY KEY (team_id, inventory_id, host)
);
CREATE INDEX IF NOT EXISTS idx_host_latest_team_result ON host_latest(team_id, result, ts);
INSERT INTO host_latest (team_id, inventory_id, host, result, ts)
SELECT team_id, inventory_id, host, result, ts FROM (
  SELECT team_id, inventory_id, host, result, ts,
    ROW_NUMBER() OVER (
      PARTITION BY team_id, inventory_id, host ORDER BY ts DESC, id DESC
    ) AS latest
  FROM host_results
  WHERE inventory_id IS NOT NULL AND inventory_id <> ''
) ranked WHERE ranked.latest = 1
ON CONFLICT (team_id, inventory_id, host) DO NOTHING;
