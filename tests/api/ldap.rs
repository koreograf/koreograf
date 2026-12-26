use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use koreograf::LdapConfig;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::common::{call_bearer, call_cookie as call, Options, TestApp};

const GROUP: &str = "cn=Plattform,ou=groups,dc=example,dc=com";
const OTHER_GROUP: &str = "cn=Other,ou=groups,dc=example,dc=com";

struct DirectoryState {
    present: bool,
    groups: Vec<String>,
}

struct Directory {
    url: String,
    state: Arc<Mutex<DirectoryState>>,
    server: tokio::task::JoinHandle<()>,
}

impl Directory {
    async fn start(username: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("ldap stub bind");
        let addr = listener.local_addr().expect("ldap stub address");
        let state = Arc::new(Mutex::new(DirectoryState {
            present: true,
            groups: vec![GROUP.to_string()],
        }));
        let shared = state.clone();
        let username = username.to_string();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let shared = shared.clone();
                let username = username.clone();
                tokio::spawn(async move {
                    let _ = serve_ldap(&mut stream, &username, &shared).await;
                });
            }
        });
        Self {
            url: format!("ldap://{addr}"),
            state,
            server,
        }
    }

    fn remove_user(&self) {
        self.state.lock().expect("directory").present = false;
    }

    fn set_groups(&self, groups: &[&str]) {
        self.state.lock().expect("directory").groups =
            groups.iter().map(|group| (*group).to_string()).collect();
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn ldap_options(url: String) -> Options {
    Options {
        mcp: false,
        ldap: Some(LdapConfig {
            url,
            mode: "ldap".into(),
            bind_dn: "cn=reader,dc=example,dc=com".into(),
            bind_password: "reader-password".into(),
            user_base: "ou=people,dc=example,dc=com".into(),
            user_filter: "(uid={username})".into(),
            username_attr: "uid".into(),
            group_attr: "memberOf".into(),
            group_base: String::new(),
            starttls: false,
            tls_insecure: false,
        }),
        ..Options::default()
    }
}

async fn closed_directory_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("closed directory bind");
    let addr = listener.local_addr().expect("closed directory address");
    drop(listener);
    format!("ldap://{addr}")
}

async fn admin_session(app: &axum::Router) -> String {
    let (status, _, cookie) = call(
        app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    cookie.expect("admin session")
}

async fn create_ldap_team(app: &axum::Router, admin: &str, name: &str) -> String {
    let (status, org, _) = call(
        app,
        "POST",
        "/api/organizations",
        Some(admin),
        None,
        Some(json!({"name": name, "description": "LDAP organization"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{org}");
    let org_id = org["id"].as_str().expect("organization id");
    let (status, team, _) = call(
        app,
        "POST",
        "/api/teams",
        Some(admin),
        None,
        Some(json!({
            "name": name,
            "description": "LDAP team",
            "ldap_group": GROUP,
            "organization_id": org_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    team["id"].as_str().expect("team id").to_string()
}

async fn ldap_login(app: &axum::Router, username: &str) {
    let (status, profile, _) = call(
        app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": username, "password": "correct horse"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert_eq!(profile["auth_source"], "ldap");
}

async fn ldap_token(app: &axum::Router, username: &str) -> String {
    let (status, _, cookie) = call(
        app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": username, "password": "correct horse"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("ldap session");
    let (status, created, _) = call(
        app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "ldap-cli"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["secret"]
        .as_str()
        .expect("token secret")
        .to_string()
}

fn membership<'a>(profile: &'a serde_json::Value, team_id: &str) -> Option<&'a serde_json::Value> {
    profile["memberships"]
        .as_array()?
        .iter()
        .find(|item| item["team_id"] == team_id)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ldap_api_token_stops_when_the_directory_drops_the_user() {
    let username = "ada";
    let directory = Directory::start(username).await;
    let harness = TestApp::boot("ldap-token-user", ldap_options(directory.url.clone()));
    let app = harness.app.clone();
    let admin = admin_session(&app).await;
    let team_id = create_ldap_team(&app, &admin, "LDAP drop").await;
    ldap_login(&app, username).await;
    let token = ldap_token(&app, username).await;

    let (status, profile) = call_bearer(&app, "GET", "/api/me", &token, None).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert_eq!(
        membership(&profile, &team_id).expect("ldap membership")["source"],
        "ldap"
    );

    directory.remove_user();
    let (status, body) = call_bearer(&app, "GET", "/api/me", &token, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], "sign_in_is_required");

    let (status, detail, _) = call(
        &app,
        "GET",
        &format!(
            "/api/users/{}",
            profile["id"].as_str().expect("ldap user id")
        ),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(
        membership(&detail, &team_id).is_none(),
        "LDAP membership stayed after the directory dropped the user: {detail}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ldap_memberships_follow_the_directory_on_token_use() {
    let username = "ada";
    let directory = Directory::start(username).await;
    let harness = TestApp::boot("ldap-token-groups", ldap_options(directory.url.clone()));
    let app = harness.app.clone();
    let admin = admin_session(&app).await;
    let ldap_team = create_ldap_team(&app, &admin, "LDAP group").await;
    let (status, org, _) = call(
        &app,
        "POST",
        "/api/organizations",
        Some(&admin),
        None,
        Some(json!({"name": "Manual org", "description": "Manual organization"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{org}");
    let (status, manual, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&admin),
        None,
        Some(json!({
            "name": "Manual team",
            "description": "Manual team",
            "organization_id": org["id"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{manual}");
    let manual_team = manual["id"].as_str().expect("manual team id").to_string();
    ldap_login(&app, username).await;
    let (status, added, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{manual_team}/members"),
        Some(&admin),
        None,
        Some(json!({"username": username, "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let token = ldap_token(&app, username).await;

    directory.set_groups(&[OTHER_GROUP]);
    let (status, profile) = call_bearer(&app, "GET", "/api/me", &token, None).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert!(
        membership(&profile, &ldap_team).is_none(),
        "LDAP membership stayed after the user left the mapped group: {profile}"
    );
    let kept = membership(&profile, &manual_team).expect("manual membership");
    assert_eq!(kept["source"], "manual");
    assert_eq!(kept["role"], "viewer");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_directory_outage_does_not_block_a_local_administrator() {
    let harness = TestApp::boot(
        "ldap-token-outage",
        ldap_options(closed_directory_url().await),
    );
    let app = harness.app.clone();
    let admin = admin_session(&app).await;
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&admin),
        None,
        Some(json!({"name": "admin-cli"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["secret"].as_str().expect("admin token");
    let (status, profile) = call_bearer(&app, "GET", "/api/me", token, None).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert_eq!(profile["username"], "admin");
    assert_eq!(profile["is_admin"], true);

    let (status, teams, _) = call(&app, "GET", "/api/teams", Some(&admin), None, None).await;
    assert_eq!(status, StatusCode::OK, "{teams}");
}

async fn serve_ldap(
    stream: &mut tokio::net::TcpStream,
    username: &str,
    state: &Arc<Mutex<DirectoryState>>,
) -> std::io::Result<()> {
    while let Some(message) = read_ldap_message(stream).await? {
        let Some(body) = ber_body(&message) else {
            return Ok(());
        };
        let Some((tag, _, id_len)) = ber_read(body) else {
            return Ok(());
        };
        if tag != 0x02 {
            return Ok(());
        }
        let message_id = &body[..id_len];
        let Some((op, _, _)) = ber_read(&body[id_len..]) else {
            return Ok(());
        };
        match op {
            0x60 => {
                let mut content = message_id.to_vec();
                content.extend(ldap_result(0x61, 0));
                stream.write_all(&ber(0x30, &content)).await?;
            }
            0x63 => {
                let (present, groups) = {
                    let snapshot = state.lock().expect("directory");
                    (snapshot.present, snapshot.groups.clone())
                };
                if present {
                    let mut content = message_id.to_vec();
                    content.extend(ldap_entry(username, &groups));
                    stream.write_all(&ber(0x30, &content)).await?;
                }
                let mut content = message_id.to_vec();
                content.extend(ldap_result(0x65, 0));
                stream.write_all(&ber(0x30, &content)).await?;
            }
            _ => return Ok(()),
        }
    }
    Ok(())
}

async fn read_ldap_message(stream: &mut tokio::net::TcpStream) -> std::io::Result<Option<Vec<u8>>> {
    let mut tag = [0u8; 1];
    match stream.read_exact(&mut tag).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut first = [0u8; 1];
    stream.read_exact(&mut first).await?;
    let mut message = vec![tag[0], first[0]];
    let len = if first[0] & 0x80 == 0 {
        usize::from(first[0])
    } else {
        let count = usize::from(first[0] & 0x7f);
        let mut bytes = vec![0u8; count];
        stream.read_exact(&mut bytes).await?;
        message.extend_from_slice(&bytes);
        bytes
            .iter()
            .fold(0usize, |value, byte| (value << 8) | usize::from(*byte))
    };
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await?;
    message.extend_from_slice(&body);
    Ok(Some(message))
}

fn ber_body(input: &[u8]) -> Option<&[u8]> {
    ber_read(input).map(|(_, body, _)| body)
}

fn ber_read(input: &[u8]) -> Option<(u8, &[u8], usize)> {
    if input.len() < 2 {
        return None;
    }
    let tag = input[0];
    let first = usize::from(input[1]);
    let (len, header) = if first & 0x80 == 0 {
        (first, 2)
    } else {
        let count = first & 0x7f;
        if count == 0 || input.len() < 2 + count {
            return None;
        }
        let len = input[2..2 + count]
            .iter()
            .fold(0usize, |value, byte| (value << 8) | usize::from(*byte));
        (len, 2 + count)
    };
    let end = header.checked_add(len)?;
    if input.len() < end {
        return None;
    }
    Some((tag, &input[header..end], end))
}

fn ber(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = body.len();
    if len < 128 {
        out.push(len as u8);
    } else {
        let mut bytes = Vec::new();
        let mut remaining = len;
        while remaining > 0 {
            bytes.push((remaining & 0xff) as u8);
            remaining >>= 8;
        }
        bytes.reverse();
        out.push(0x80 | bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    out.extend_from_slice(body);
    out
}

fn ldap_result(tag: u8, code: u8) -> Vec<u8> {
    let body = vec![0x0a, 0x01, code, 0x04, 0x00, 0x04, 0x00];
    ber(tag, &body)
}

fn ldap_entry(username: &str, groups: &[String]) -> Vec<u8> {
    let email = format!("{username}@example.com");
    let group_values: Vec<&str> = groups.iter().map(String::as_str).collect();
    let attributes = [
        ("uid", vec![username]),
        ("cn", vec!["Directory User"]),
        ("displayName", vec!["Directory User"]),
        ("mail", vec![email.as_str()]),
        ("memberOf", group_values),
    ];
    let mut list = Vec::new();
    for (name, values) in attributes {
        let mut partial = ber(0x04, name.as_bytes());
        let mut set = Vec::new();
        for value in values {
            set.extend(ber(0x04, value.as_bytes()));
        }
        partial.extend(ber(0x31, &set));
        list.extend(ber(0x30, &partial));
    }
    let mut body = ber(
        0x04,
        format!("uid={username},ou=people,dc=example,dc=com").as_bytes(),
    );
    body.extend(ber(0x30, &list));
    ber(0x64, &body)
}
