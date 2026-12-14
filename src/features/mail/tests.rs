use super::service::{validate_notify_events, validate_recipients, warn_plain};
use crate::config::{parse_smtp_config, Config, CookieSecure, LocalJobs, RunnerMode, SmtpTls};
use std::path::PathBuf;

fn config_with_plain_smtp() -> Config {
    let smtp = parse_smtp_config(
        "mail.example.test",
        "2525",
        "koreograf@example.test",
        "",
        None,
        "plain",
    )
    .expect("smtp")
    .expect("configured");
    Config {
        bind: "127.0.0.1:0".into(),
        data_dir: PathBuf::from("data"),
        data_host: None,
        web_dir: PathBuf::from("web"),
        examples_dir: PathBuf::from("examples"),
        admin_user: "admin".into(),
        admin_password: None,
        runner: RunnerMode::Local,
        container_image: false,
        job_timeout_secs: 60,
        job_output_lines: 8000,
        job_log_retention_days: 30,
        workflow_run_retention_days: 90,
        hook_delivery_retention_days: 30,
        max_concurrent_jobs: 4,
        max_concurrent_jobs_per_team: 2,
        local_jobs: LocalJobs::Admins,
        project_roots: Vec::new(),
        ldap: None,
        smtp: Some(smtp),
        hsts: false,
        cookie_secure: CookieSecure::Auto,
        trusted_proxy: false,
        mcp: true,
        public_url: Vec::new(),
    }
}

#[test]
fn recipients_are_validated_and_control_characters_are_rejected() {
    let good = validate_recipients(&[
        " ops@example.test ".to_string(),
        "ops@example.test".to_string(),
        "oncall@example.test".to_string(),
    ])
    .expect("valid");
    assert_eq!(good, vec!["ops@example.test", "oncall@example.test"]);
    for bad in [
        "not-an-address",
        "ops@example.test\r\nBcc: evil@example.test",
        "ops@example.test\nX-Evil: 1",
        "a b@example.test",
    ] {
        assert!(validate_recipients(&[bad.to_string()]).is_err(), "{bad}");
    }
}

#[test]
fn notification_events_default_to_failed() {
    assert_eq!(validate_notify_events("").expect("default"), "failed");
    assert_eq!(validate_notify_events("both").expect("both"), "both");
    assert!(validate_notify_events("success").is_err());
    assert!(validate_notify_events("never").is_err());
}

#[test]
fn a_plain_smtp_connection_writes_a_warning() {
    let cfg = config_with_plain_smtp();
    assert_eq!(cfg.smtp.as_ref().map(|item| item.tls), Some(SmtpTls::Plain));
    let buffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    struct Writer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Writer {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log").extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Writer {
        type Writer = Writer;
        fn make_writer(&'a self) -> Self::Writer {
            Writer(self.0.clone())
        }
    }
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(Writer(buffer.clone()))
        .finish();
    tracing::subscriber::with_default(subscriber, || warn_plain(&cfg));
    let text = String::from_utf8(buffer.lock().expect("log").clone()).expect("utf-8");
    assert!(text.contains("SMTP TLS is off"), "{text}");
}

#[test]
fn long_subject_lines_use_folded_short_encoded_words() {
    let subject = "A very long template name that keeps going and going with unicode and more words to fold the header neatly";
    let encoded = super::service::encode_header(subject);
    let header = format!("Subject: {encoded}");
    let lines: Vec<&str> = header.split("\r\n").collect();
    assert!(lines.len() > 1, "the header is not folded");
    for line in lines {
        assert!(line.len() <= 76, "subject line too long: {line}");
        let value = line
            .strip_prefix("Subject: ")
            .or_else(|| line.strip_prefix(' '));
        let value = value.expect("subject line prefix");
        assert!(value.starts_with("=?UTF-8?B?"), "{line}");
        assert!(value.ends_with("?="), "{line}");
    }
}
