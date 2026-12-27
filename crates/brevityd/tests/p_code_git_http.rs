use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::process::Command;
use uuid::Uuid;

use brevity_core::manifest::Manifest;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "code-git-test-root-key";

async fn spawn_test_server(max_push_bytes: u64) -> (String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_git_http_{run_id}"));
    let config = Config {
        bind_addr: "127.0.0.1:0".to_owned(),
        pgproxy_bind_addr: "127.0.0.1:0".to_owned(),
        s3_gateway_bind_addr: "127.0.0.1:0".to_owned(),
        fs_grpc_bind_addr: "127.0.0.1:0".to_owned(),
        tls_cert_path: None,
        tls_key_path: None,
        database_url: std::env::var("BREVITY_DATABASE_URL").unwrap_or_else(|_| {
            "postgres://brevity:brevity@127.0.0.1:5432/brevity_control".to_owned()
        }),
        pg_admin_url: std::env::var("BREVITY_PG_ADMIN_URL")
            .unwrap_or_else(|_| "postgres://brevity:brevity@127.0.0.1:5432/postgres".to_owned()),
        s3_endpoint: std::env::var("BREVITY_S3_ENDPOINT")
            .unwrap_or_else(|_| "http://127.0.0.1:9000".to_owned()),
        s3_bucket: std::env::var("BREVITY_S3_BUCKET")
            .unwrap_or_else(|_| "brevity-local".to_owned()),
        s3_access_key: std::env::var("BREVITY_S3_ACCESS_KEY")
            .unwrap_or_else(|_| "brevity".to_owned()),
        s3_secret_key: std::env::var("BREVITY_S3_SECRET_KEY")
            .unwrap_or_else(|_| "brevitysecret".to_owned()),
        s3_region: "us-east-1".to_owned(),
        fs_root: base_dir.join("fs"),
        git_root: base_dir.join("git"),
        git_bin: "git".to_owned(),
        git_max_push_bytes: max_push_bytes,
        recovery_dir: base_dir.join("recovery"),
        pgbackrest_stanza: "brevity".to_owned(),
        pgbackrest_bin: "pgbackrest".to_owned(),
        pg_bin_dir: None,
        root_key: TEST_ROOT_KEY.to_owned(),
        master_key: MasterKey::from_hex(TEST_MASTER_HEX).unwrap(),
        cors_origins: vec![],
    };

    let state = AppState::init(config).await.expect("state init");
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}"), state, base_dir)
}

fn git_auth_header(token: &str) -> String {
    let b64 = STANDARD.encode(format!("x-access-token:{token}"));
    format!("http.extraHeader=Authorization: Basic {b64}")
}

async fn run_git(cwd: Option<&Path>, token: Option<&str>, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    if let Some(tok) = token {
        cmd.arg("-c").arg(git_auth_header(tok));
    }
    cmd.args(args);
    cmd.output().await.expect("git command failed to spawn")
}

#[tokio::test]
async fn p2_smart_http_clone_push_concurrency_and_agent_guards() {
    let (base_url, _state, base_dir) = spawn_test_server(134_217_728).await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("p2-code-{suffix}");
    let other_tenant = format!("p2-other-{suffix}");

    for slug in [&tenant_slug, &other_tenant] {
        let resp = http
            .post(format!("{base_url}/v1/tenants"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&json!({ "slug": slug }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    let user_email = format!("owner-{suffix}@example.com");
    let user_pass = "StrongPassword123!";
    let add_user = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/users"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "email": user_email, "password": user_pass, "role": "owner" }))
        .send()
        .await
        .unwrap();
    assert_eq!(add_user.status(), StatusCode::CREATED);

    let login_resp = http
        .post(format!("{base_url}/v1/auth/login"))
        .json(&json!({ "email": user_email, "password": user_pass }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let jwt = login_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let pat_resp = http
        .post(format!("{base_url}/v1/auth/tokens"))
        .bearer_auth(&jwt)
        .json(&json!({ "name": "cli-test" }))
        .send()
        .await
        .unwrap();
    assert_eq!(pat_resp.status(), StatusCode::CREATED);
    let user_pat = pat_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let agent_rw_resp = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "hermes-bot",
            "app_scopes": { "mode": "list", "apps": ["agents"] },
            "capabilities": ["db:migrate", "code:write"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_rw_resp.status(), StatusCode::CREATED);
    let agent_rw = agent_rw_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let agent_ro_resp = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "reader-bot",
            "app_scopes": { "mode": "list", "apps": ["agents"] },
            "capabilities": ["code:read"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_ro_resp.status(), StatusCode::CREATED);
    let agent_ro = agent_ro_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "agents"
[[repos]]
name = "assistant"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    let apply_resp = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&agent_rw)
        .json(&manifest)
        .send()
        .await
        .unwrap();
    assert_eq!(apply_resp.status(), StatusCode::OK);

    let repo_url = format!("{base_url}/v1/git/{tenant_slug}/agents/assistant.git");

    let unauth = http
        .get(format!("{repo_url}/info/refs?service=git-upload-pack"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert!(unauth
        .headers()
        .get("www-authenticate")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("Basic "));

    let wrong_tenant = http
        .get(format!(
            "{base_url}/v1/git/{other_tenant}/agents/assistant.git/info/refs?service=git-upload-pack"
        ))
        .bearer_auth(&agent_rw)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_tenant.status(), StatusCode::FORBIDDEN);

    let ro_push_refs = http
        .get(format!("{repo_url}/info/refs?service=git-receive-pack"))
        .bearer_auth(&agent_ro)
        .send()
        .await
        .unwrap();
    assert_eq!(ro_push_refs.status(), StatusCode::FORBIDDEN);

    let repos_before: Vec<Value> = http
        .get(format!("{base_url}/v1/apps/agents/repos"))
        .bearer_auth(&agent_ro)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repos_before.len(), 1);
    assert_eq!(repos_before[0]["name"], "assistant");
    assert_eq!(repos_before[0]["is_empty"], true);
    assert_eq!(
        repos_before[0]["clone_path"],
        format!("/v1/git/{tenant_slug}/agents/assistant.git")
    );

    let clone_user = base_dir.join("clone_user");
    let out = run_git(
        None,
        Some(&user_pat),
        &["clone", &repo_url, clone_user.to_str().unwrap()],
    )
    .await;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    assert!(run_git(Some(&clone_user), None, &["config", "user.email", &user_email]).await.status.success());
    assert!(run_git(Some(&clone_user), None, &["config", "user.name", "Owner"]).await.status.success());
    std::fs::write(clone_user.join("README.md"), "# Assistant\n").unwrap();
    let big_compressible = "brevity-git-gzip-test-line-0123456789\n".repeat(1500);
    std::fs::write(clone_user.join("skills.txt"), &big_compressible).unwrap();
    assert!(run_git(Some(&clone_user), None, &["add", "."]).await.status.success());
    assert!(run_git(Some(&clone_user), None, &["commit", "-m", "initial commit"]).await.status.success());
    let push_user = run_git(Some(&clone_user), Some(&user_pat), &["push", "-u", "origin", "main"]).await;
    assert!(
        push_user.status.success(),
        "user push failed: {}",
        String::from_utf8_lossy(&push_user.stderr)
    );

    let repos_after: Vec<Value> = http
        .get(format!("{base_url}/v1/apps/agents/repos"))
        .bearer_auth(&agent_ro)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repos_after[0]["is_empty"], false);
    assert!(repos_after[0]["head_sha"].as_str().unwrap().len() == 40);

    let clone_a = base_dir.join("clone_a");
    let clone_b = base_dir.join("clone_b");
    assert!(run_git(None, Some(&agent_rw), &["clone", &repo_url, clone_a.to_str().unwrap()]).await.status.success());
    assert!(run_git(None, Some(&agent_rw), &["clone", &repo_url, clone_b.to_str().unwrap()]).await.status.success());

    for d in [&clone_a, &clone_b] {
        assert!(run_git(Some(d), None, &["config", "user.email", "hermes@brevity.local"]).await.status.success());
        assert!(run_git(Some(d), None, &["config", "user.name", "Hermes"]).await.status.success());
    }

    std::fs::write(clone_a.join("a.txt"), "from agent A\n").unwrap();
    assert!(run_git(Some(&clone_a), None, &["add", "."]).await.status.success());
    assert!(run_git(Some(&clone_a), None, &["commit", "-m", "agent A commit"]).await.status.success());
    let push_a = run_git(Some(&clone_a), Some(&agent_rw), &["push", "origin", "main"]).await;
    assert!(push_a.status.success(), "{}", String::from_utf8_lossy(&push_a.stderr));

    std::fs::write(clone_b.join("b.txt"), "from agent B\n").unwrap();
    assert!(run_git(Some(&clone_b), None, &["add", "."]).await.status.success());
    assert!(run_git(Some(&clone_b), None, &["commit", "-m", "agent B commit"]).await.status.success());
    let push_b_stale = run_git(Some(&clone_b), Some(&agent_rw), &["push", "origin", "main"]).await;
    assert!(!push_b_stale.status.success());

    let push_b_force = run_git(Some(&clone_b), Some(&agent_rw), &["push", "--force", "origin", "main"]).await;
    assert!(
        !push_b_force.status.success(),
        "agent force push must be rejected"
    );

    let rebase_b = run_git(Some(&clone_b), Some(&agent_rw), &["pull", "--rebase", "origin", "main"]).await;
    assert!(rebase_b.status.success(), "{}", String::from_utf8_lossy(&rebase_b.stderr));
    let push_b_ok = run_git(Some(&clone_b), Some(&agent_rw), &["push", "origin", "main"]).await;
    assert!(push_b_ok.status.success(), "{}", String::from_utf8_lossy(&push_b_ok.stderr));

    assert!(run_git(Some(&clone_b), None, &["checkout", "-b", "agent/temp"]).await.status.success());
    std::fs::write(clone_b.join("branch.txt"), "temp\n").unwrap();
    assert!(run_git(Some(&clone_b), None, &["add", "."]).await.status.success());
    assert!(run_git(Some(&clone_b), None, &["commit", "-m", "branch commit"]).await.status.success());
    assert!(run_git(Some(&clone_b), Some(&agent_rw), &["push", "origin", "agent/temp"]).await.status.success());

    let agent_delete = run_git(Some(&clone_b), Some(&agent_rw), &["push", "origin", ":agent/temp"]).await;
    assert!(
        !agent_delete.status.success(),
        "agent branch delete must be rejected"
    );

    let user_delete = run_git(Some(&clone_user), Some(&user_pat), &["push", "origin", ":agent/temp"]).await;
    assert!(
        user_delete.status.success(),
        "user branch delete should succeed: {}",
        String::from_utf8_lossy(&user_delete.stderr)
    );

    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let audit_rows: Vec<Value> = http
        .get(format!("{base_url}/v1/tenants/{tenant_slug}/audit?limit=100"))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(audit_rows
        .iter()
        .any(|r| r["surface"] == "git_http" && r["action"] == "git_push" && r["agent_id"] == "hermes-bot"));
    assert!(audit_rows
        .iter()
        .any(|r| r["surface"] == "git_http" && r["action"] == "git_fetch"));

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[tokio::test]
async fn p2_smart_http_enforces_max_push_bytes() {
    let (base_url, _state, base_dir) = spawn_test_server(4096).await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("p2-cap-{suffix}");

    assert_eq!(
        http.post(format!("{base_url}/v1/tenants"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&json!({ "slug": tenant_slug }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    let tok: String = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "cap-bot",
            "app_scopes": { "mode": "all" },
            "capabilities": ["db:migrate", "code:write"]
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let manifest = Manifest::parse_str("version = 1\n[app]\nname = \"codeapp\"\n[[repos]]\nname = \"big\"\n")
        .unwrap()
        .into_resolved()
        .unwrap();
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply"))
            .bearer_auth(&tok)
            .json(&manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let repo_url = format!("{base_url}/v1/git/{tenant_slug}/codeapp/big.git");
    let oversized = vec![b'x'; 8192];
    let resp = http
        .post(format!("{repo_url}/git-receive-pack"))
        .bearer_auth(&tok)
        .body(oversized)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let _ = std::fs::remove_dir_all(&base_dir);
}
