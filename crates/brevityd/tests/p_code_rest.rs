use std::path::PathBuf;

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
const TEST_ROOT_KEY: &str = "code-rest-test-root-key";

async fn spawn_test_server() -> (String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_code_rest_{run_id}"));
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
        git_max_push_bytes: 134_217_728,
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

#[tokio::test]
async fn p3_code_rest_empty_commit_browse_diff_and_merge() {
    let (base_url, _state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("p3-code-{suffix}");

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

    let user_email = format!("dev-{suffix}@example.com");
    let user_pass = "StrongPassword123!";
    assert_eq!(
        http.post(format!("{base_url}/v1/tenants/{tenant_slug}/users"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&json!({ "email": user_email, "password": user_pass, "role": "owner" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    let user_jwt: String = http
        .post(format!("{base_url}/v1/auth/login"))
        .json(&json!({ "email": user_email, "password": user_pass }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let agent_tok: String = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "coder-bot",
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
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply"))
            .bearer_auth(&agent_tok)
            .json(&manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let refs_empty: Value = http
        .get(format!("{base_url}/v1/apps/agents/repos/assistant/refs"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(refs_empty["is_empty"], true);
    assert_eq!(refs_empty["branches"], json!([]));

    let tree_empty: Value = http
        .get(format!("{base_url}/v1/apps/agents/repos/assistant/tree"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tree_empty["is_empty"], true);
    assert_eq!(tree_empty["entries"], json!([]));

    let commits_empty: Value = http
        .get(format!("{base_url}/v1/apps/agents/repos/assistant/commits"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(commits_empty["commits"], json!([]));

    let first_put = http
        .put(format!(
            "{base_url}/v1/apps/agents/repos/assistant/file?tenant={tenant_slug}"
        ))
        .bearer_auth(&user_jwt)
        .json(&json!({
            "branch": "main",
            "path": "agents/followup/SOUL.md",
            "content": "line 1\nline 2\n",
            "message": "seed followup soul",
            "expected_head_sha": null
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first_put.status(), StatusCode::OK);
    let c1: Value = first_put.json().await.unwrap();
    let sha1 = c1["commit_sha"].as_str().unwrap().to_owned();
    assert_eq!(sha1.len(), 40);

    let clone_dir = base_dir.join("verify_clone");
    let b64 = STANDARD.encode(format!("x-access-token:{agent_tok}"));
    let clone_out = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-c")
        .arg(format!("http.extraHeader=Authorization: Basic {b64}"))
        .args([
            "clone",
            &format!("{base_url}/v1/git/{tenant_slug}/agents/assistant.git"),
            clone_dir.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(clone_out.status.success());
    assert_eq!(
        std::fs::read_to_string(clone_dir.join("agents/followup/SOUL.md")).unwrap(),
        "line 1\nline 2\n"
    );

    let stale_put = http
        .put(format!("{base_url}/v1/apps/agents/repos/assistant/file"))
        .bearer_auth(&agent_tok)
        .json(&json!({
            "branch": "main",
            "path": "README.md",
            "content": "stale\n",
            "message": "should conflict",
            "expected_head_sha": null
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_put.status(), StatusCode::CONFLICT);

    let bad_ref = http
        .get(format!("{base_url}/v1/apps/agents/repos/assistant/tree?ref=-bad"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ref.status(), StatusCode::BAD_REQUEST);

    let bad_path = http
        .get(format!("{base_url}/v1/apps/agents/repos/assistant/blob?path=../escape"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_path.status(), StatusCode::BAD_REQUEST);

    let create_b = http
        .post(format!("{base_url}/v1/apps/agents/repos/assistant/branches"))
        .bearer_auth(&agent_tok)
        .json(&json!({ "name": "agent/skill-update", "from_ref": "main" }))
        .send()
        .await
        .unwrap();
    assert_eq!(create_b.status(), StatusCode::CREATED);

    let branch_put = http
        .put(format!("{base_url}/v1/apps/agents/repos/assistant/file"))
        .bearer_auth(&agent_tok)
        .json(&json!({
            "branch": "agent/skill-update",
            "path": "skills/git.md",
            "content": "# Git Skill\n",
            "message": "add git skill",
            "expected_head_sha": sha1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(branch_put.status(), StatusCode::OK);
    let sha_branch = branch_put.json::<Value>().await.unwrap()["commit_sha"]
        .as_str()
        .unwrap()
        .to_owned();

    let main_put = http
        .put(format!(
            "{base_url}/v1/apps/agents/repos/assistant/file?tenant={tenant_slug}"
        ))
        .bearer_auth(&user_jwt)
        .json(&json!({
            "branch": "main",
            "path": "README.md",
            "content": "# Assistant Repo\n",
            "message": "add readme",
            "expected_head_sha": sha1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(main_put.status(), StatusCode::OK);
    let sha_main2 = main_put.json::<Value>().await.unwrap()["commit_sha"]
        .as_str()
        .unwrap()
        .to_owned();

    let diff_resp: Value = http
        .get(format!(
            "{base_url}/v1/apps/agents/repos/assistant/diff?base=main&head=agent/skill-update"
        ))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(diff_resp["files"][0]["path"], "skills/git.md");
    assert!(diff_resp["patch"].as_str().unwrap().contains("# Git Skill"));

    let agent_merge_del = http
        .post(format!("{base_url}/v1/apps/agents/repos/assistant/merge"))
        .bearer_auth(&agent_tok)
        .json(&json!({
            "source_branch": "agent/skill-update",
            "target_branch": "main",
            "delete_source": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_merge_del.status(), StatusCode::FORBIDDEN);

    let clean_merge = http
        .post(format!(
            "{base_url}/v1/apps/agents/repos/assistant/merge?tenant={tenant_slug}"
        ))
        .bearer_auth(&user_jwt)
        .json(&json!({
            "source_branch": "agent/skill-update",
            "target_branch": "main",
            "expected_target_sha": sha_main2,
            "delete_source": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(clean_merge.status(), StatusCode::OK);
    let merged: Value = clean_merge.json().await.unwrap();
    assert_eq!(merged["fast_forward"], false);
    assert_eq!(merged["deleted_source"], true);
    let sha_merged = merged["commit_sha"].as_str().unwrap().to_owned();
    assert_ne!(sha_merged, sha_branch);

    let blob_after: Value = http
        .get(format!(
            "{base_url}/v1/apps/agents/repos/assistant/blob?ref=main&path=skills/git.md"
        ))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(blob_after["content"], "# Git Skill\n");

    let tree_sub: Value = http
        .get(format!(
            "{base_url}/v1/apps/agents/repos/assistant/tree?ref=main&path=agents/followup"
        ))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tree_sub["entries"][0]["name"], "SOUL.md");

    let commits_list: Value = http
        .get(format!("{base_url}/v1/apps/agents/repos/assistant/commits?ref=main&limit=10"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(commits_list["commits"].as_array().unwrap().len(), 4);
    assert_eq!(commits_list["commits"][0]["author_email"], user_email);

    assert_eq!(
        http.post(format!("{base_url}/v1/apps/agents/repos/assistant/branches"))
            .bearer_auth(&agent_tok)
            .json(&json!({ "name": "agent/conflict", "from_ref": "main" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        http.put(format!("{base_url}/v1/apps/agents/repos/assistant/file"))
            .bearer_auth(&agent_tok)
            .json(&json!({
                "branch": "agent/conflict",
                "path": "README.md",
                "content": "agent version\n",
                "message": "agent edit readme",
                "expected_head_sha": sha_merged
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.put(format!(
            "{base_url}/v1/apps/agents/repos/assistant/file?tenant={tenant_slug}"
        ))
        .bearer_auth(&user_jwt)
        .json(&json!({
            "branch": "main",
            "path": "README.md",
            "content": "human version\n",
            "message": "human edit readme",
            "expected_head_sha": sha_merged
        }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );

    let conflict_merge = http
        .post(format!(
            "{base_url}/v1/apps/agents/repos/assistant/merge?tenant={tenant_slug}"
        ))
        .bearer_auth(&user_jwt)
        .json(&json!({
            "source_branch": "agent/conflict",
            "target_branch": "main"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_merge.status(), StatusCode::CONFLICT);
    let conflict_body: Value = conflict_merge.json().await.unwrap();
    assert_eq!(conflict_body["code"], "merge_conflict");
    assert_eq!(conflict_body["conflicts"], json!(["README.md"]));

    let _ = std::fs::remove_dir_all(&base_dir);
}
