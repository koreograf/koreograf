#![forbid(unsafe_code)]

use std::process;

use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if run_special(&args) {
        return Ok(());
    }
    if run_command(&args).await? {
        return Ok(());
    }
    init_logging();
    let cfg = koreograf::Config::from_env()?;
    tracing::info!(
        mode = cfg.runner.in_container(cfg.container_image).as_str(),
        ldap = cfg.ldap.is_some(),
        "configuration loaded"
    );
    koreograf::serve(cfg).await
}

fn run_special(args: &[String]) -> bool {
    if let Some(kind) = koreograf::askpass_kind(args) {
        let prompt = args.get(1).map(String::as_str).unwrap_or_default();
        match koreograf::askpass(kind, prompt) {
            Ok(answer) => println!("{answer}"),
            Err(err) => {
                eprintln!("{err}");
                process::exit(1);
            }
        }
        return true;
    }
    if koreograf::git_ssh_requested(args) {
        let rest = args.iter().skip(1).map(String::as_str);
        if let Err(err) = koreograf::git_ssh(rest) {
            eprintln!("{err}");
            process::exit(1);
        }
        return true;
    }
    if koreograf::entrypoint_requested(args) {
        if let Err(err) = koreograf::entrypoint(args) {
            eprintln!("{err}");
            process::exit(1);
        }
        return true;
    }
    false
}

async fn run_command(args: &[String]) -> anyhow::Result<bool> {
    if koreograf::healthcheck_requested(args) {
        let code = koreograf::healthcheck().await?;
        process::exit(code);
    }
    if koreograf::version_requested(args) {
        println!("{}", koreograf::version_line());
        return Ok(true);
    }
    if koreograf::doctor_requested(args) {
        let code = koreograf::doctor().await?;
        process::exit(code);
    }
    if koreograf::db_migrate_requested(args) {
        let code = koreograf::db_migrate(args).await?;
        process::exit(code);
    }
    if koreograf::mcp::requested(args) {
        init_mcp_logging();
        if let Err(err) = koreograf::mcp::run().await {
            eprintln!("{err}");
            process::exit(1);
        }
        return Ok(true);
    }
    Ok(false)
}

fn init_mcp_logging() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("koreograf=info"));
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .init();
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("koreograf=info,tower_http=info"));
    let json = std::env::var("KOREOGRAF_LOG_FORMAT")
        .map(|value| value.eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if json {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }
}
