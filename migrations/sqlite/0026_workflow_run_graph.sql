ALTER TABLE workflow_jobs ADD COLUMN graph TEXT NOT NULL DEFAULT '{}';
UPDATE workflow_jobs
SET graph = COALESCE(
  (SELECT workflows.graph FROM workflows WHERE workflows.id = workflow_jobs.workflow_id),
  '{}'
);
