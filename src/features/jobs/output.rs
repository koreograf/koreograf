use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::backend::Backend;
use crate::features::jobs::store::NewEvent;

const FLUSH_LINES: usize = 50;
pub(crate) const FLUSH_AFTER: Duration = Duration::from_millis(200);

pub(crate) struct OutputQueue {
    events: Vec<(String, String)>,
    last_flush: Instant,
}

impl OutputQueue {
    pub(crate) fn new() -> Self {
        Self {
            events: Vec::new(),
            last_flush: Instant::now(),
        }
    }

    pub(crate) fn push(&mut self, stream: &str, line: &str) {
        self.events.push((stream.to_string(), line.to_string()));
    }

    pub(crate) fn due(&self) -> bool {
        self.events.len() >= FLUSH_LINES || self.last_flush.elapsed() >= FLUSH_AFTER
    }

    pub(crate) fn flush(&mut self, backend: &dyn Backend, job_id: &str) {
        if !self.events.is_empty() {
            let events: Vec<NewEvent<'_>> = self
                .events
                .iter()
                .map(|(stream, line)| NewEvent { stream, line })
                .collect();
            if let Err(error) = backend.insert_events(job_id, &events) {
                tracing::warn!(%job_id, %error, "job output batch was not stored");
            }
            self.events.clear();
        }
        self.last_flush = Instant::now();
    }
}

pub(crate) struct JobOutput {
    jobs: Mutex<HashMap<String, Hosts>>,
}

struct Hosts {
    stored: String,
    written: String,
}

impl JobOutput {
    pub(crate) fn new() -> Self {
        Self {
            jobs: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn host_line(&self, backend: &dyn Backend, job_id: &str, line: &str) {
        let stored = match self.read(job_id) {
            Some(stored) => stored,
            None => {
                let stored = backend
                    .job(job_id)
                    .ok()
                    .flatten()
                    .map(|job| job.failed_hosts)
                    .unwrap_or_else(|| "[]".into());
                if let Ok(mut jobs) = self.jobs.lock() {
                    jobs.entry(job_id.to_string()).or_insert_with(|| Hosts {
                        written: stored.clone(),
                        stored: stored.clone(),
                    });
                }
                stored
            }
        };
        let Some(next) = crate::runner::observe_host_line(&stored, line) else {
            return;
        };
        let changed = match self.jobs.lock() {
            Ok(mut jobs) => match jobs.get_mut(job_id) {
                Some(hosts) if hosts.stored == stored => {
                    hosts.stored = next.clone();
                    true
                }
                _ => false,
            },
            Err(_) => false,
        };
        if !changed {
            return;
        }
        if backend.set_failed_hosts(job_id, &next).is_ok() {
            if let Ok(mut jobs) = self.jobs.lock() {
                if let Some(hosts) = jobs.get_mut(job_id) {
                    hosts.written = next;
                }
            }
        }
    }

    fn read(&self, job_id: &str) -> Option<String> {
        self.jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.get(job_id).map(|hosts| hosts.stored.clone()))
    }

    pub(crate) fn flush_pending(&self, backend: &dyn Backend, job_id: &str) {
        let pending = self.jobs.lock().ok().and_then(|jobs| {
            jobs.get(job_id)
                .map(|hosts| (hosts.stored.clone(), hosts.written.clone()))
        });
        let Some((stored, written)) = pending else {
            return;
        };
        if stored != written && backend.set_failed_hosts(job_id, &stored).is_ok() {
            if let Ok(mut jobs) = self.jobs.lock() {
                if let Some(hosts) = jobs.get_mut(job_id) {
                    hosts.written = stored;
                }
            }
        }
    }

    pub(crate) fn flush(&self, backend: &dyn Backend, job_id: &str) {
        let pending = self
            .jobs
            .lock()
            .ok()
            .and_then(|mut jobs| jobs.remove(job_id));
        if let Some(hosts) = pending {
            if hosts.stored != hosts.written {
                if let Err(err) = backend.set_failed_hosts(job_id, &hosts.stored) {
                    tracing::warn!(
                        job_id,
                        error = %err,
                        "Could not store the failed host results"
                    );
                }
            }
        }
    }
}
