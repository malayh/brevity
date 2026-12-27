use std::path::PathBuf;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use sqlx::{Connection, PgConnection};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevity_core::manifest::Manifest;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, pgproxy, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p2-test-root-key";

async fn spawn_test_server() -> (String, u16, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p2_{run_id}"));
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
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(http_listener, app).await.unwrap();
    });

    let pg_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pg_port = pg_listener.local_addr().unwrap().port();
    let acceptor = pgproxy::build_tls_acceptor(&state.config).unwrap();
    let pg_state = state.clone();
    tokio::spawn(async move {
        let _ = pgproxy::serve(pg_listener, pg_state, acceptor).await;
    });

    (format!("http://{http_addr}"), pg_port, state, base_dir)
}

#[tokio::test]
async fn p2_db_dataplane_end_to_end() {
    let (base_url, pg_port, _state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("p2-acme-{suffix}");

    let t_resp = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "slug": tenant_slug }))
        .send()
        .await
        .unwrap();
    assert_eq!(t_resp.status(), StatusCode::CREATED);

    let mig_token = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "migrator",
            "app_scopes": { "mode": "all" },
            "capabilities": ["db:migrate", "db:write"]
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

    let crm_manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "crm"
[[migrations]]
id = "0001_contacts"
up = """
CREATE TABLE contacts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email TEXT NOT NULL UNIQUE,
    full_name TEXT NOT NULL,
    score INT NOT NULL DEFAULT 0
);
"""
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
up = """
CREATE TABLE invoices (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    contact_email TEXT NOT NULL,
    amount_cents INT NOT NULL
);
"""
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply"))
            .bearer_auth(&mig_token)
            .json(&crm_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply"))
            .bearer_auth(&mig_token)
            .json(&billing_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let crm_tok_body: Value = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "crm-bot",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["db:write", "direct:pg"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let crm_token = crm_tok_body["token"].as_str().unwrap().to_owned();
    let crm_token_id = crm_tok_body["metadata"]["id"].as_str().unwrap().to_owned();

    let cross_token = http
        .post(format!("{base_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "analyst-bot",
            "app_scopes": { "mode": "list", "apps": ["crm", "billing"] },
            "capabilities": ["db:write", "direct:pg"]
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

    let schema_resp: Value = http
        .get(format!("{base_url}/v1/apps/crm/db/schema"))
        .bearer_auth(&crm_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(schema_resp["tables"][0]["name"], "contacts");

    let ins_resp = http
        .post(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
        .bearer_auth(&crm_token)
        .json(&json!([
            { "email": "alice@example.com", "full_name": "Alice Smith", "score": 90 },
            { "email": "bob@example.com", "full_name": "Bob Jones", "score": 40 }
        ]))
        .send()
        .await
        .unwrap();
    assert_eq!(ins_resp.status(), StatusCode::CREATED);
    let inserted: Vec<Value> = ins_resp.json().await.unwrap();
    assert_eq!(inserted.len(), 2);

    let filtered_resp = http
        .get(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?score=gte.50&order=score.desc"
        ))
        .header("Prefer", "count=exact")
        .bearer_auth(&crm_token)
        .send()
        .await
        .unwrap();
    assert_eq!(filtered_resp.status(), StatusCode::OK);
    assert_eq!(
        filtered_resp
            .headers()
            .get("x-total-count")
            .unwrap()
            .to_str()
            .unwrap(),
        "1"
    );
    let filtered: Vec<Value> = filtered_resp.json().await.unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0]["email"], "alice@example.com");

    let bad_patch = http
        .patch(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
        .bearer_auth(&crm_token)
        .json(&json!({ "score": 100 }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_patch.status(), StatusCode::BAD_REQUEST);

    let good_patch = http
        .patch(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?email=eq.bob@example.com"
        ))
        .bearer_auth(&crm_token)
        .json(&json!({ "score": 75 }))
        .send()
        .await
        .unwrap();
    assert_eq!(good_patch.status(), StatusCode::OK);
    let patched: Vec<Value> = good_patch.json().await.unwrap();
    assert_eq!(patched[0]["score"], 75);

    let bad_del = http
        .delete(format!("{base_url}/v1/apps/crm/db/tables/contacts"))
        .bearer_auth(&crm_token)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_del.status(), StatusCode::BAD_REQUEST);

    let good_del = http
        .delete(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?email=eq.bob@example.com"
        ))
        .bearer_auth(&crm_token)
        .send()
        .await
        .unwrap();
    assert_eq!(good_del.status(), StatusCode::OK);
    let del_body: Value = good_del.json().await.unwrap();
    assert_eq!(del_body["deleted"], 1);

    let inv_resp = http
        .post(format!("{base_url}/v1/apps/billing/db/tables/invoices"))
        .bearer_auth(&cross_token)
        .json(&json!({ "contact_email": "alice@example.com", "amount_cents": 19900 }))
        .send()
        .await
        .unwrap();
    assert_eq!(inv_resp.status(), StatusCode::CREATED);

    let join_resp = http
        .post(format!("{base_url}/v1/db/sql"))
        .bearer_auth(&cross_token)
        .json(&json!({
            "sql": "SELECT c.full_name, i.amount_cents, current_setting('brevity.agent_id', true) AS agent \
                    FROM crm.contacts c JOIN billing.invoices i ON i.contact_email = c.email \
                    WHERE i.amount_cents >= $1",
            "params": [10000]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(join_resp.status(), StatusCode::OK);
    let join_body: Value = join_resp.json().await.unwrap();
    assert_eq!(join_body["rows"][0][0], "Alice Smith");
    assert_eq!(join_body["rows"][0][1], 19900);
    assert_eq!(join_body["rows"][0][2], "analyst-bot");

    let denied_cross = http
        .post(format!("{base_url}/v1/db/sql"))
        .bearer_auth(&crm_token)
        .json(&json!({
            "sql": "SELECT * FROM billing.invoices",
            "params": []
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_cross.status(), StatusCode::FORBIDDEN);

    let reset_escape = http
        .post(format!("{base_url}/v1/apps/crm/db/sql"))
        .bearer_auth(&crm_token)
        .json(&json!({
            "sql": "RESET ROLE; SELECT * FROM billing.invoices",
            "params": []
        }))
        .send()
        .await
        .unwrap();
    assert!(
        reset_escape.status() == StatusCode::FORBIDDEN
            || reset_escape.status() == StatusCode::UNPROCESSABLE_ENTITY
    );

    let set_role_escape = http
        .post(format!("{base_url}/v1/apps/crm/db/sql"))
        .bearer_auth(&crm_token)
        .json(&json!({
            "sql": "SET ROLE brevity",
            "params": []
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(set_role_escape.status(), StatusCode::FORBIDDEN);

    let plain_opts = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(pg_port)
        .username("brevity")
        .password(&crm_token)
        .database("crm")
        .ssl_mode(PgSslMode::Disable);
    assert!(PgConnection::connect_with(&plain_opts).await.is_err());

    let tls_opts = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(pg_port)
        .username("brevity")
        .password(&crm_token)
        .database("crm")
        .ssl_mode(PgSslMode::Require);
    let mut pg_conn = PgConnection::connect_with(&tls_opts).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM contacts")
        .fetch_one(&mut pg_conn)
        .await
        .unwrap();
    assert_eq!(count, 1);

    let inserted_via_wire: String = sqlx::query_scalar(
        "INSERT INTO contacts (email, full_name, score) VALUES ('carol@example.com', 'Carol', 88) RETURNING email",
    )
    .fetch_one(&mut pg_conn)
    .await
    .unwrap();
    assert_eq!(inserted_via_wire, "carol@example.com");

    let drop_res = sqlx::query("DROP TABLE contacts")
        .execute(&mut pg_conn)
        .await;
    assert!(drop_res.is_err());

    let revoke_resp = http
        .delete(format!(
            "{base_url}/v1/tenants/{tenant_slug}/tokens/{crm_token_id}"
        ))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let after_revoke = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&mut pg_conn)
        .await;
    assert!(after_revoke.is_err());

    let _ = std::fs::remove_dir_all(&base_dir);
}
