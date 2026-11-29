use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::backend::Backend;
use crate::features::jobs::store::NewEvent;

const FLUSH_LINES: usize = 50;
const FLUSH_AFTER: Duration = Duration::from_millis(200);

pub(crate) struct JobOutput {
    jobs: Mutex<HashMap<String, Arc<Mutex<Pending>>>>,
}

struct Pending {
    events: Vec<(String, String)>,
    hosts: Option<Hosts>,
    last_flush: Instant,
}

struct Hosts {
    stored: String,
    written: String,
}

pub(crate) async fn watch(state: crate::Shared, job_id: String) {
    let mut tick = tokio::time::interval(FLUSH_AFTER);
    loop {
        tick.tick().await;
        let flush = state.clone();
        let id = job_id.clone();
        let _ = tokio::task::spawn_blocking(move || {
            flush.flush_pending_job_output(&id);
        })
        .await;
    }
}

impl JobOutput {
    pub(crate) fn new() -> Self {
        Self {
            jobs: Mutex::new(HashMap::new()),
        }
    }

    fn pending(&self, job_id: &str) -> Option<Arc<Mutex<Pending>>> {
        let mut jobs = self.jobs.lock().ok()?;
        Some(
            jobs.entry(job_id.to_string())
                .or_insert_with(|| {
                    Arc::new(Mutex::new(Pending {
                        events: Vec::new(),
                        hosts: None,
                        last_flush: Instant::now(),
                    }))
                })
                .clone(),
        )
    }

    pub(crate) fn event(&self, backend: &dyn Backend, job_id: &str, stream: &str, line: &str) {
        let Some(pending) = self.pending(job_id) else {
            return;
        };
        let Ok(mut buffer) = pending.lock() else {
            return;
        };
        buffer.events.push((stream.to_string(), line.to_string()));
        if buffer.events.len() >= FLUSH_LINES || buffer.last_flush.elapsed() >= FLUSH_AFTER {
            buffer.flush(backend, job_id);
        }
    }

    pub(crate) fn host_line(&self, backend: &dyn Backend, job_id: &str, line: &str) {
        let Some(pending) = self.pending(job_id) else {
            return;
        };
        let Ok(mut buffer) = pending.lock() else {
            return;
        };
        if buffer.hosts.is_none() {
            let stored = backend
                .job(job_id)
                .ok()
                .flatten()
                .map(|job| job.failed_hosts)
                .unwrap_or_else(|| "[]".into());
            buffer.hosts = Some(Hosts {
                written: stored.clone(),
                stored,
            });
        }
        let Some(hosts) = buffer.hosts.as_mut() else {
            return;
        };
        let Some(next) = crate::runner::observe_host_line(&hosts.stored, line) else {
            return;
        };
        hosts.stored = next;
        if buffer.last_flush.elapsed() >= FLUSH_AFTER {
            buffer.flush(backend, job_id);
        }
    }

    pub(crate) fn flush(&self, backend: &dyn Backend, job_id: &str) {
        let pending = self
            .jobs
            .lock()
            .ok()
            .and_then(|mut jobs| jobs.remove(job_id));
        if let Some(pending) = pending {
            if let Ok(mut buffer) = pending.lock() {
                buffer.flush(backend, job_id);
            }
        }
    }

    pub(crate) fn flush_pending(&self, backend: &dyn Backend, job_id: &str) {
        let pending = self
            .jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.get(job_id).cloned());
        if let Some(pending) = pending {
            if let Ok(mut buffer) = pending.lock() {
                buffer.flush(backend, job_id);
            }
        }
    }
}

impl Pending {
    fn flush(&mut self, backend: &dyn Backend, job_id: &str) {
        if !self.events.is_empty() {
            let events: Vec<NewEvent<'_>> = self
                .events
                .iter()
                .map(|(stream, line)| NewEvent { stream, line })
                .collect();
            let _ = backend.insert_events(job_id, &events);
            self.events.clear();
        }
        if let Some(hosts) = &mut self.hosts {
            if hosts.stored != hosts.written
                && backend.set_failed_hosts(job_id, &hosts.stored).is_ok()
            {
                hosts.written = hosts.stored.clone();
            }
        }
        self.last_flush = Instant::now();
    }
}
