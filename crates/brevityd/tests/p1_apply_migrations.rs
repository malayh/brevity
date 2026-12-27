use std::path::PathBuf;
use std::str::FromStr;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, PgConnection, Row};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevity_core::manifest::Manifest;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p1-test-root-key";

async fn spawn_test_server() -> (String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p1_{run_id}"));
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

async fn connect_as_role(
    state: &AppState,
    tenant_id: Uuid,
    db_name: &str,
    role_name: &str,
) -> PgConnection {
    let row = sqlx::query(
        "SELECT password_ciphertext, nonce FROM pg_role_credentials WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(tenant_id)
    .bind(role_name)
    .fetch_one(&state.control_pool)
    .await
    .unwrap();
    let ct: Vec<u8> = row.get("password_ciphertext");
    let nonce: Vec<u8> = row.get("nonce");
    let pw = String::from_utf8(state.config.master_key.decrypt(&ct, &nonce).unwrap()).unwrap();
    let mut opts = PgConnectOptions::from_str(&state.config.pg_admin_url).unwrap();
    opts = opts.database(db_name).username(role_name).password(&pw);
    PgConnection::connect_with(&opts).await.unwrap()
}

#[tokio::test]
async fn p1_apply_migrations_end_to_end() {
    let (base_url, state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("p1-acme-{suffix}");

    let tenant_resp = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "slug": tenant_slug }))
        .send()
        .await
        .unwrap();
    assert_eq!(tenant_resp.status(), StatusCode::CREATED);
    let tenant: Value = tenant_resp.json().await.unwrap();
    let tenant_id = Uuid::parse_str(tenant["id"].as_str().unwrap()).unwrap();
    let tenant_uid = tenant["uid"].as_str().unwrap().to_owned();
    let tenant_db = tenant["pg_db_name"].as_str().unwrap().to_owned();

    let mig_tok_resp = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "migrator",
            "app_scopes": { "mode": "all" },
            "capabilities": ["db:migrate", "db:write"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mig_tok_resp.status(), StatusCode::CREATED);
    let mig_token = mig_tok_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let ro_tok_resp = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "reader",
            "app_scopes": { "mode": "all" },
            "capabilities": ["db:read"]
        }))
        .send()
        .await
        .unwrap();
    let ro_token = ro_tok_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let billing_tok_resp = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "billing-mig",
            "app_scopes": { "mode": "list", "apps": ["billing"] },
            "capabilities": ["db:migrate"]
        }))
        .send()
        .await
        .unwrap();
    let billing_token = billing_tok_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let manifest_v1_toml = r#"
version = 1

[app]
name = "crm"
description = "Customer relationship management"

[[buckets]]
name = "attachments"
public_read = false

[[buckets]]
name = "exports"

[[dirs]]
path = "imports"

[[dirs]]
path = "reports/monthly"

[[repos]]
name = "crm-scripts"

[[repos]]
name = "legacy_tools"
default_branch = "trunk"

[[migrations]]
id = "0001_init_contacts"
up = """
CREATE TABLE contacts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email TEXT NOT NULL UNIQUE,
    full_name TEXT NOT NULL,
    notes TEXT DEFAULT '',
    embedding vector(1536),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX contacts_notes_trgm_idx ON contacts USING gin (notes gin_trgm_ops);
"""

[[migrations]]
id = "0002_contacts_email_idx"
transactional = false
up = "CREATE INDEX CONCURRENTLY IF NOT EXISTS contacts_full_name_idx ON contacts (full_name);"
"#;
    let manifest_v1 = Manifest::parse_str(manifest_v1_toml)
        .unwrap()
        .into_resolved()
        .unwrap();

    let denied_cap = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&ro_token)
        .json(&manifest_v1)
        .send()
        .await
        .unwrap();
    assert_eq!(denied_cap.status(), StatusCode::FORBIDDEN);

    let denied_scope = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&billing_token)
        .json(&manifest_v1)
        .send()
        .await
        .unwrap();
    assert_eq!(denied_scope.status(), StatusCode::FORBIDDEN);

    let apply1_resp = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&manifest_v1)
        .send()
        .await
        .unwrap();
    assert_eq!(apply1_resp.status(), StatusCode::OK);
    let apply1: Value = apply1_resp.json().await.unwrap();
    assert_eq!(apply1["app"], "crm");
    assert_eq!(apply1["schema_version"], 2);
    assert_eq!(
        apply1["applied_migrations"],
        json!(["0001_init_contacts", "0002_contacts_email_idx"])
    );
    assert_eq!(apply1["skipped_migrations"], json!([]));
    assert_eq!(apply1["buckets"], json!(["attachments", "exports"]));
    assert_eq!(apply1["dirs"], json!(["imports", "reports/monthly"]));
    assert_eq!(apply1["repos"], json!(["crm-scripts", "legacy_tools"]));
    assert_eq!(apply1["warnings"], json!([]));

    let health_resp = http.get(format!("{base_url}/healthz")).send().await.unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);
    let health_body: Value = health_resp.json().await.unwrap();
    assert_eq!(health_body["git"], "ok");

    let scripts_repo_head = base_dir
        .join("git")
        .join(&tenant_uid)
        .join("crm")
        .join("crm-scripts.git")
        .join("HEAD");
    assert_eq!(
        std::fs::read_to_string(&scripts_repo_head).unwrap().trim(),
        "ref: refs/heads/main"
    );
    let legacy_repo_head = base_dir
        .join("git")
        .join(&tenant_uid)
        .join("crm")
        .join("legacy_tools.git")
        .join("HEAD");
    assert_eq!(
        std::fs::read_to_string(&legacy_repo_head).unwrap().trim(),
        "ref: refs/heads/trunk"
    );

    let apply_repeat_resp = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&manifest_v1)
        .send()
        .await
        .unwrap();
    assert_eq!(apply_repeat_resp.status(), StatusCode::OK);
    let apply_repeat: Value = apply_repeat_resp.json().await.unwrap();
    assert_eq!(apply_repeat["schema_version"], 2);
    assert_eq!(apply_repeat["applied_migrations"], json!([]));
    assert_eq!(
        apply_repeat["skipped_migrations"],
        json!(["0001_init_contacts", "0002_contacts_email_idx"])
    );

    let mut drifted = manifest_v1.clone();
    drifted.migrations[0].up.push_str("\nSELECT 1;");
    let drift_resp = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&drifted)
        .send()
        .await
        .unwrap();
    assert_eq!(drift_resp.status(), StatusCode::CONFLICT);
    let drift_body: Value = drift_resp.json().await.unwrap();
    assert_eq!(drift_body["code"], "migration_drift");

    let mut broken = manifest_v1.clone();
    broken
        .migrations
        .push(brevity_core::manifest::ResolvedMigration {
            id: "0003_bad_sql".to_owned(),
            up: "CREATE TABLE temp_should_rollback (id INT); SELECT * FROM nonexistent_table_xyz;"
                .to_owned(),
            down: None,
            transactional: true,
        });
    let broken_resp = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&broken)
        .send()
        .await
        .unwrap();
    assert_eq!(broken_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let mut manifest_v2 = manifest_v1.clone();
    manifest_v2.buckets.retain(|b| b.name.as_str() != "exports");
    manifest_v2.dirs.retain(|d| d.path != "imports");
    manifest_v2
        .repos
        .retain(|r| r.name.as_str() != "legacy_tools");
    manifest_v2
        .migrations
        .push(brevity_core::manifest::ResolvedMigration {
            id: "0003_add_deals".to_owned(),
            up: "CREATE TABLE deals (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), title TEXT NOT NULL, amount INT NOT NULL);".to_owned(),
            down: None,
            transactional: true,
        });
    let apply2_resp = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&manifest_v2)
        .send()
        .await
        .unwrap();
    assert_eq!(apply2_resp.status(), StatusCode::OK);
    let apply2: Value = apply2_resp.json().await.unwrap();
    assert_eq!(apply2["schema_version"], 3);
    assert_eq!(apply2["applied_migrations"], json!(["0003_add_deals"]));
    assert_eq!(
        apply2["warnings"],
        json!([
            "orphaned_bucket: exports",
            "orphaned_dir: imports",
            "orphaned_repo: legacy_tools"
        ])
    );
    assert!(legacy_repo_head.is_file());

    let mut rw_conn = connect_as_role(
        &state,
        tenant_id,
        &tenant_db,
        &format!("u_{tenant_uid}_crm_rw"),
    )
    .await;
    let inserted_title: String = sqlx::query_scalar(
        "INSERT INTO crm.deals (title, amount) VALUES ('Enterprise', 5000) RETURNING title",
    )
    .fetch_one(&mut rw_conn)
    .await
    .unwrap();
    assert_eq!(inserted_title, "Enterprise");

    let rollback_check = sqlx::query("SELECT 1 FROM crm.temp_should_rollback")
        .fetch_optional(&mut rw_conn)
        .await;
    assert!(rollback_check.is_err());

    let mut ro_conn = connect_as_role(
        &state,
        tenant_id,
        &tenant_db,
        &format!("u_{tenant_uid}_crm_ro"),
    )
    .await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM crm.deals")
        .fetch_one(&mut ro_conn)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let ro_insert = sqlx::query("INSERT INTO crm.deals (title, amount) VALUES ('Denied', 1)")
        .execute(&mut ro_conn)
        .await;
    assert!(ro_insert.is_err());

    let mut manifest_v3 = manifest_v2.clone();
    manifest_v3
        .migrations
        .push(brevity_core::manifest::ResolvedMigration {
            id: "0004_concurrent_test".to_owned(),
            up: "CREATE TABLE activities (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), body TEXT NOT NULL);".to_owned(),
            down: None,
            transactional: true,
        });
    let req_a = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&manifest_v3)
        .send();
    let req_b = http
        .post(format!("{base_url}/v1/apps/apply"))
        .bearer_auth(&mig_token)
        .json(&manifest_v3)
        .send();
    let (res_a, res_b) = tokio::join!(req_a, req_b);
    let res_a = res_a.unwrap();
    let res_b = res_b.unwrap();
    assert_eq!(res_a.status(), StatusCode::OK);
    assert_eq!(res_b.status(), StatusCode::OK);
    let body_a: Value = res_a.json().await.unwrap();
    let body_b: Value = res_b.json().await.unwrap();
    let total_applied = body_a["applied_migrations"].as_array().unwrap().len()
        + body_b["applied_migrations"].as_array().unwrap().len();
    assert_eq!(total_applied, 1);

    let apps_list: Vec<Value> = http
        .get(format!("{base_url}/v1/apps"))
        .bearer_auth(&mig_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(apps_list.len(), 1);
    assert_eq!(apps_list[0]["slug"], "crm");
    assert_eq!(apps_list[0]["schema_version"], 4);

    let app_detail: Value = http
        .get(format!("{base_url}/v1/apps/crm"))
        .bearer_auth(&mig_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(app_detail["migrations"].as_array().unwrap().len(), 4);
    assert_eq!(app_detail["repos"].as_array().unwrap().len(), 2);

    let catalog_resp: Value = http
        .get(format!("{base_url}/v1/tenants/{tenant_slug}/catalog"))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog_resp["apps"][0]["repos"].as_array().unwrap().len(), 2);

    let migs_list: Vec<Value> = http
        .get(format!("{base_url}/v1/apps/crm/migrations"))
        .bearer_auth(&mig_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(migs_list.len(), 4);
    assert_eq!(migs_list[3]["id"], "0004_concurrent_test");

    let audit_rows: Vec<Value> = http
        .get(format!("{base_url}/v1/tenants/{tenant_slug}/audit"))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(audit_rows.iter().any(|r| r["action"] == "app_apply"));

    let _ = std::fs::remove_dir_all(&base_dir);
}
