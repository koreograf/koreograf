use std::time::Duration;

use base64::Engine as _;
use lettre::address::{Address, Envelope};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{
    Certificate, CertificateStore, Tls, TlsParameters, TlsVersion,
};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use uuid::Uuid;

use crate::config::{Config, SmtpConfig, SmtpTls};
use crate::db::NewMailDelivery;
use crate::error::{ApiError, AppResult};
use crate::Shared;

const MAX_RECIPIENTS: usize = 100;
const SMTP_TIMEOUT: Duration = Duration::from_secs(15);
const SEND_ATTEMPTS: usize = 3;
const RETRY_BACKOFF: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(400)];

pub fn validate_recipients(raw: &[String]) -> AppResult<Vec<String>> {
    if raw.len() > MAX_RECIPIENTS {
        return Err(ApiError::bad("too_many_email_recipients"));
    }
    let mut out = Vec::new();
    for item in raw {
        if item
            .chars()
            .any(|ch| ch == '\r' || ch == '\n' || ch.is_control())
        {
            return Err(invalid_address(item));
        }
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = trimmed
            .parse::<Address>()
            .map_err(|_| invalid_address(trimmed))?;
        let value = parsed.to_string();
        if !out.contains(&value) {
            out.push(value);
        }
    }
    Ok(out)
}

fn invalid_address(value: &str) -> ApiError {
    let shown: String = value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect();
    ApiError::bad_vars("email_address_is_invalid", [("address", shown)])
}

pub fn validate_notify_events(raw: &str) -> AppResult<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "failed" => Ok("failed".to_string()),
        "succeeded" => Ok("succeeded".to_string()),
        "both" => Ok("both".to_string()),
        _ => Err(ApiError::bad("notification_event_is_invalid")),
    }
}

fn parse_recipients(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn should_notify(events: &str, status: &str) -> bool {
    match status {
        "failed" => matches!(events, "failed" | "both"),
        "successful" => matches!(events, "succeeded" | "both"),
        _ => false,
    }
}

pub fn warn_plain(cfg: &Config) {
    if cfg
        .smtp
        .as_ref()
        .is_some_and(|smtp| smtp.tls == SmtpTls::Plain)
    {
        tracing::warn!("SMTP TLS is off; email is sent over a plain connection");
    }
}

pub(crate) fn notify_job(state: &Shared, job_id: &str) {
    if state.cfg.smtp.is_none() {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let state = state.clone();
    let job_id = job_id.to_string();
    handle.spawn(async move {
        if let Err(err) = deliver_job(&state, &job_id).await {
            tracing::warn!(job_id = %job_id, error = %err, "Could not send job email");
        }
    });
}

pub(crate) fn notify_workflow(state: &Shared, run_id: &str) {
    if state.cfg.smtp.is_none() {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let state = state.clone();
    let run_id = run_id.to_string();
    handle.spawn(async move {
        if let Err(err) = deliver_workflow(&state, &run_id).await {
            tracing::warn!(workflow_job = %run_id, error = %err, "Could not send workflow email");
        }
    });
}

struct MailContent {
    team_id: String,
    kind: &'static str,
    target_id: String,
    template_name: String,
    recipients: Vec<String>,
    subject: String,
    body: String,
}

async fn deliver_job(state: &Shared, job_id: &str) -> AppResult<()> {
    let job = state.store().job(job_id)?.ok_or(ApiError::NotFound)?;
    let Some(template_id) = job.template_id.as_deref() else {
        return Ok(());
    };
    let Some(template) = state.store().template(template_id)? else {
        return Ok(());
    };
    if !should_notify(&template.notify_events, &job.status) {
        return Ok(());
    }
    let recipients = parse_recipients(&template.notify_recipients);
    if recipients.is_empty() {
        return Ok(());
    }
    let start = job
        .started_at
        .clone()
        .unwrap_or_else(|| job.created_at.clone());
    let end = job.finished_at.as_deref().unwrap_or(&start);
    let body = mail_body(&[
        ("Template", template.name.as_str()),
        ("Job ID", job.id.as_str()),
        ("Result", job.status.as_str()),
        ("Start", start.as_str()),
        ("Duration", &duration_text(&start, end)),
        ("Link", &page_link(&state.cfg, "jobs", &job.id)),
    ]);
    let subject = format!(
        "Koreograf job {}: {}",
        job.status,
        sanitize_header(&template.name)
    );
    send_and_record(
        state,
        MailContent {
            team_id: job.team_id.clone(),
            kind: "job",
            target_id: job.id.clone(),
            template_name: template.name.clone(),
            recipients,
            subject,
            body,
        },
    )
    .await
}

async fn deliver_workflow(state: &Shared, run_id: &str) -> AppResult<()> {
    let run = state
        .store()
        .workflow_job(run_id)?
        .ok_or(ApiError::NotFound)?;
    let Some(workflow_id) = run.workflow_id.as_deref() else {
        return Ok(());
    };
    let Some(workflow) = state.store().workflow(workflow_id)? else {
        return Ok(());
    };
    if !should_notify(&workflow.notify_events, &run.status) {
        return Ok(());
    }
    let recipients = parse_recipients(&workflow.notify_recipients);
    if recipients.is_empty() {
        return Ok(());
    }
    let start = run.created_at.clone();
    let end = run.finished_at.as_deref().unwrap_or(&start);
    let body = mail_body(&[
        ("Workflow", workflow.name.as_str()),
        ("Run ID", run.id.as_str()),
        ("Result", run.status.as_str()),
        ("Start", start.as_str()),
        ("Duration", &duration_text(&start, end)),
        ("Link", &page_link(&state.cfg, "runs", &run.id)),
    ]);
    let subject = format!(
        "Koreograf workflow {}: {}",
        run.status,
        sanitize_header(&workflow.name)
    );
    send_and_record(
        state,
        MailContent {
            team_id: run.team_id.clone(),
            kind: "workflow",
            target_id: run.id.clone(),
            template_name: workflow.name.clone(),
            recipients,
            subject,
            body,
        },
    )
    .await
}

pub(crate) fn spawn_test(
    state: &Shared,
    team_id: String,
    recipient: String,
    id: String,
) -> Result<(), ApiError> {
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| ApiError::Internal("no async runtime for mail".into()))?;
    let state = state.clone();
    handle.spawn(async move {
        let content = MailContent {
            team_id,
            kind: "test",
            target_id: String::new(),
            template_name: String::new(),
            recipients: vec![recipient],
            subject: "Koreograf test email".into(),
            body: "This is a test email from Koreograf.\n".into(),
        };
        if let Err(err) = send_and_record_with_id(&state, id.as_str(), content).await {
            tracing::warn!(error = %err, "Could not send test email");
        }
    });
    Ok(())
}

async fn send_and_record(state: &Shared, content: MailContent) -> AppResult<()> {
    let id = Uuid::new_v4().to_string();
    send_and_record_with_id(state, &id, content).await
}

async fn send_and_record_with_id(state: &Shared, id: &str, content: MailContent) -> AppResult<()> {
    let result = send_with_retry(state, &content).await;
    let (status, error) = match result {
        Ok(()) => ("sent", String::new()),
        Err(err) => ("failed", err),
    };
    let recipients = serde_json::to_string(&content.recipients).unwrap_or_else(|_| "[]".into());
    state.store().insert_mail_delivery(&NewMailDelivery {
        id,
        team_id: &content.team_id,
        kind: content.kind,
        target_id: &content.target_id,
        template_name: &content.template_name,
        recipients: &recipients,
        status,
        error: &error,
    })?;
    if status == "failed" {
        tracing::warn!(
            kind = content.kind,
            target = %content.target_id,
            recipients = ?content.recipients,
            error = %error,
            "Email delivery failed"
        );
    } else {
        tracing::info!(
            kind = content.kind,
            target = %content.target_id,
            recipients = ?content.recipients,
            "Email delivery sent"
        );
    }
    Ok(())
}

async fn send_with_retry(state: &Shared, content: &MailContent) -> Result<(), String> {
    let smtp = state
        .cfg
        .smtp
        .as_ref()
        .ok_or_else(|| "SMTP is not configured.".to_string())?;
    let from = smtp
        .from
        .parse::<Address>()
        .map_err(|_| "SMTP sender address is invalid.".to_string())?;
    let recipients = content
        .recipients
        .iter()
        .map(|item| {
            item.parse::<Address>()
                .map_err(|_| "An email recipient address is invalid.".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let envelope = Envelope::new(Some(from), recipients)
        .map_err(|_| "The email envelope is invalid.".to_string())?;
    let raw = build_message(smtp, content);
    let transport = build_transport(smtp)?;
    let mut attempt = 0;
    loop {
        attempt += 1;
        match transport
            .send_raw(&envelope, raw.as_bytes())
            .await
            .map_err(|err| err.to_string())
        {
            Ok(_) => return Ok(()),
            Err(err) if attempt >= SEND_ATTEMPTS => return Err(err),
            Err(_) => {
                if let Some(delay) = RETRY_BACKOFF.get(attempt - 1) {
                    tokio::time::sleep(*delay).await;
                }
            }
        }
    }
}

fn build_transport(smtp: &SmtpConfig) -> Result<AsyncSmtpTransport<Tokio1Executor>, String> {
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(smtp.host.clone())
        .port(smtp.port)
        .timeout(Some(SMTP_TIMEOUT));
    if smtp.tls != SmtpTls::Plain {
        let params = tls_parameters(&smtp.host)?;
        let tls = match smtp.tls {
            SmtpTls::Implicit => Tls::Wrapper(params),
            _ => Tls::Required(params),
        };
        builder = builder.tls(tls);
    }
    if !smtp.username.is_empty() {
        builder = builder.credentials(Credentials::new(
            smtp.username.clone(),
            smtp.password().to_string(),
        ));
    }
    Ok(builder.build())
}

fn tls_parameters(host: &str) -> Result<TlsParameters, String> {
    let mut builder = TlsParameters::builder(host.to_string())
        .certificate_store(CertificateStore::None)
        .set_min_tls_version(TlsVersion::Tlsv12);
    let native = rustls_native_certs::load_native_certs();
    if !native.errors.is_empty() {
        tracing::warn!(
            errors = ?native.errors,
            "Some native root certificates could not be read for SMTP"
        );
    }
    for cert in native.certs {
        let cert = Certificate::from_der(cert.as_ref().to_vec())
            .map_err(|_| "A native root certificate cannot be used for SMTP.".to_string())?;
        builder = builder.add_root_certificate(cert);
    }
    let company = crate::tls::load_company_cas()?;
    for cert in company.certs {
        let cert = Certificate::from_der(cert.as_ref().to_vec())
            .map_err(|_| "A company CA certificate cannot be used for SMTP.".to_string())?;
        builder = builder.add_root_certificate(cert);
    }
    builder
        .build_rustls()
        .map_err(|err| format!("SMTP TLS could not be configured: {err}"))
}

fn build_message(smtp: &SmtpConfig, content: &MailContent) -> String {
    let date = jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .strftime("%a, %d %b %Y %H:%M:%S %z")
        .to_string();
    let message_id = Uuid::new_v4();
    let subject = encode_header(&content.subject);
    let body = wrap_base64(content.body.as_bytes());
    format!(
        "From: {}\r\nTo: {}\r\nSubject: {}\r\nDate: {}\r\nMessage-ID: <{}@koreograf>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        smtp.from,
        content.recipients.join(", "),
        subject,
        date,
        message_id,
        body
    )
}

fn mail_body(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (name, value) in fields {
        let clean: String = value
            .chars()
            .map(|ch| {
                if ch.is_control() && ch != '\n' {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        out.push_str(name);
        out.push_str(": ");
        out.push_str(&clean);
        out.push('\n');
    }
    out
}

fn duration_text(start: &str, end: &str) -> String {
    let (Ok(start), Ok(end)) = (
        start.parse::<jiff::Timestamp>(),
        end.parse::<jiff::Timestamp>(),
    ) else {
        return "unknown".to_string();
    };
    format!("{}s", end.duration_since(start).as_secs().max(0))
}

fn page_link(cfg: &Config, section: &str, id: &str) -> String {
    let base = cfg
        .public_url
        .first()
        .map(|value| value.trim_end_matches('/').to_string())
        .unwrap_or_else(|| {
            let port = cfg
                .bind
                .rsplit(':')
                .next()
                .and_then(|value| value.parse::<u16>().ok())
                .unwrap_or(8080);
            format!("http://localhost:{port}")
        });
    format!("{base}/#/{section}/{id}")
}

fn sanitize_header(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch == '\r' || ch == '\n' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

pub(super) fn encode_header(value: &str) -> String {
    let clean = sanitize_header(value);
    let mut words = Vec::new();
    let mut chunk = String::new();
    let mut bytes = 0usize;
    for ch in clean.chars() {
        let len = ch.len_utf8();
        if bytes + len > 45 && !chunk.is_empty() {
            words.push(encoded_word(&chunk));
            chunk.clear();
            bytes = 0;
        }
        chunk.push(ch);
        bytes += len;
    }
    if !chunk.is_empty() || words.is_empty() {
        words.push(encoded_word(&chunk));
    }
    words.join("\r\n ")
}

fn encoded_word(value: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(value.as_bytes());
    format!("=?UTF-8?B?{encoded}?=")
}

fn wrap_base64(input: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(input);
    encoded
        .as_bytes()
        .chunks(76)
        .map(|chunk| String::from_utf8_lossy(chunk).to_string())
        .collect::<Vec<_>>()
        .join("\r\n")
}
