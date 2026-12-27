use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevity_core::manifest::Manifest;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p5-test-root-key";

async fn spawn_test_server() -> (String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p5_{run_id}"));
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
        pgbackrest_stanza: std::env::var("BREVITY_PGBACKREST_STANZA")
            .unwrap_or_else(|_| "brevity".to_owned()),
        pgbackrest_bin: std::env::var("BREVITY_PGBACKREST_BIN")
            .unwrap_or_else(|_| "pgbackrest".to_owned()),
        pg_bin_dir: std::env::var("BREVITY_PG_BIN_DIR").ok().map(PathBuf::from),
        root_key: TEST_ROOT_KEY.to_owned(),
        master_key: MasterKey::from_hex(TEST_MASTER_HEX).unwrap(),
        cors_origins: vec![],
    };

    let state = AppState::init(config).await.expect("state init");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}"), state, base_dir)
}

fn trigger_base_backup() {
    let out = Command::new("docker")
        .args([
            "exec",
            "-u",
            "postgres",
            "deploy-postgres-1",
            "pgbackrest",
            "--stanza=brevity",
            "backup",
        ])
        .output()
        .expect("docker exec pgbackrest backup");
    assert!(
        out.status.success(),
        "pgbackrest backup failed: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p5_pitr_recovery_end_to_end() {
    let (base_url, state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let acme_slug = format!("p5-acme-{suffix}");
    let globex_slug = format!("p5-globex-{suffix}");

    for slug in [&acme_slug, &globex_slug] {
        assert_eq!(
            http.post(format!("{base_url}/v1/tenants"))
                .bearer_auth(TEST_ROOT_KEY)
                .json(&json!({ "slug": slug }))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED
        );
    }

    let crm_manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "crm"
[[migrations]]
id = "0001_contacts"
up = "CREATE TABLE contacts (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), name TEXT NOT NULL);"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    let billing_manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "billing"
[[migrations]]
id = "0001_invoices"
up = "CREATE TABLE invoices (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), label TEXT NOT NULL);"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    for (slug, manifest) in [
        (&acme_slug, &crm_manifest),
        (&acme_slug, &billing_manifest),
        (&globex_slug, &crm_manifest),
    ] {
        assert_eq!(
            http.post(format!("{base_url}/v1/apps/apply?tenant={slug}"))
                .bearer_auth(TEST_ROOT_KEY)
                .json(manifest)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
    }

    let acme_crm_tok = http
        .post(format!("{base_url}/v1/tenants/{acme_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "acme-crm-bot",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["db:write"]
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

    let acme_billing_tok = http
        .post(format!("{base_url}/v1/tenants/{acme_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "acme-billing-bot",
            "app_scopes": { "mode": "list", "apps": ["billing"] },
            "capabilities": ["db:write"]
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

    let globex_crm_tok = http
        .post(format!("{base_url}/v1/tenants/{globex_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "globex-crm-bot",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["db:write"]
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

    assert_eq!(
        http.post(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
            .bearer_auth(&acme_crm_tok)
            .json(&json!({ "name": "Alice" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/billing/db/tables/invoices"))
            .bearer_auth(&acme_billing_tok)
            .json(&json!({ "label": "Inv-Before" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
            .bearer_auth(&globex_crm_tok)
            .json(&json!({ "name": "Globex-Before" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    trigger_base_backup();

    assert_eq!(
        http.post(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
            .bearer_auth(&acme_crm_tok)
            .json(&json!({ "name": "Alice-WAL" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    tokio::time::sleep(Duration::from_millis(500)).await;
    let t1: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&state.admin_pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    assert_eq!(
        http.delete(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?allow_full_delete=true"
        ))
        .bearer_auth(&acme_crm_tok)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/billing/db/tables/invoices"))
            .bearer_auth(&acme_billing_tok)
            .json(&json!({ "label": "Inv-After-T1" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
            .bearer_auth(&globex_crm_tok)
            .json(&json!({ "name": "Globex-After-T1" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    let _ = sqlx::query("SELECT pg_switch_wal()")
        .execute(&state.admin_pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;

    let start_resp = http
        .post(format!("{base_url}/v1/tenants/{acme_slug}/recovery"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "target_time": t1.to_rfc3339(), "app": "crm" }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), StatusCode::ACCEPTED);
    let job: Value = start_resp.json().await.unwrap();
    let job_id = job["id"].as_str().unwrap().to_owned();
    let staging_name = job["staging_name"].as_str().unwrap().to_owned();

    let deadline = Instant::now() + Duration::from_secs(180);
    let mut final_job = job;
    while Instant::now() < deadline {
        let status_resp: Value = http
            .get(format!(
                "{base_url}/v1/tenants/{acme_slug}/recovery/{job_id}"
            ))
            .bearer_auth(TEST_ROOT_KEY)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let st = status_resp["status"].as_str().unwrap().to_owned();
        final_job = status_resp;
        if st == "ready" || st == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(
        final_job["status"], "ready",
        "PITR job did not reach ready: {final_job}"
    );

    let inspect_resp = http
        .post(format!("{base_url}/v1/apps/crm/db/sql"))
        .bearer_auth(&acme_crm_tok)
        .json(&json!({
            "sql": format!(r#"SELECT name FROM "{staging_name}".contacts ORDER BY name ASC"#),
            "params": []
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(inspect_resp.status(), StatusCode::OK);
    let inspect_body: Value = inspect_resp.json().await.unwrap();
    assert_eq!(inspect_body["rows"], json!([["Alice"], ["Alice-WAL"]]));

    let promote_resp = http
        .post(format!(
            "{base_url}/v1/tenants/{acme_slug}/recovery/{job_id}/promote"
        ))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap();
    assert_eq!(promote_resp.status(), StatusCode::OK);
    let promoted: Value = promote_resp.json().await.unwrap();
    assert_eq!(promoted["status"], "promoted");

    let acme_contacts: Vec<Value> = http
        .get(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?order=name.asc"
        ))
        .bearer_auth(&acme_crm_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let acme_names: Vec<&str> = acme_contacts
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(acme_names, vec!["Alice", "Alice-WAL"]);

    let post_promote_insert = http
        .post(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
        .bearer_auth(&acme_crm_tok)
        .json(&json!({ "name": "Bob-Post-Promote" }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_promote_insert.status(), StatusCode::CREATED);

    let billing_invoices: Vec<Value> = http
        .get(format!(
            "{base_url}/v1/apps/billing/db/tables/invoices?order=label.asc"
        ))
        .bearer_auth(&acme_billing_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let billing_labels: Vec<&str> = billing_invoices
        .iter()
        .map(|r| r["label"].as_str().unwrap())
        .collect();
    assert_eq!(billing_labels, vec!["Inv-After-T1", "Inv-Before"]);

    let globex_contacts: Vec<Value> = http
        .get(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?order=name.asc"
        ))
        .bearer_auth(&globex_crm_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let globex_names: Vec<&str> = globex_contacts
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(globex_names, vec!["Globex-After-T1", "Globex-Before"]);

    let cleanup_resp = http
        .delete(format!(
            "{base_url}/v1/tenants/{acme_slug}/recovery/{job_id}"
        ))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap();
    assert_eq!(cleanup_resp.status(), StatusCode::OK);
    let cleaned: Value = cleanup_resp.json().await.unwrap();
    assert_eq!(cleaned["status"], "cleaned");

    assert!(!state.config.recovery_dir.join(&job_id).exists());
    let _ = std::fs::remove_dir_all(&base_dir);
}
