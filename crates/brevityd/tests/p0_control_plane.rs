use std::path::PathBuf;
use std::str::FromStr;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, PgConnection, Row};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p0-test-root-key";

async fn spawn_test_server() -> (String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p0_{run_id}"));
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
async fn p0_control_plane_end_to_end() {
    let (base_url, state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let slug1 = format!("acme-{suffix}");
    let slug2 = format!("globex-{suffix}");

    assert!(state.config.fs_root.is_dir());
    assert!(state.config.recovery_dir.is_dir());

    let health_resp = http
        .get(format!("{base_url}/healthz"))
        .send()
        .await
        .unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);
    let health: Value = health_resp.json().await.unwrap();
    assert_eq!(health, json!({ "db": "ok", "s3": "ok", "fs": "ok" }));

    let admin_email = format!("admin-{suffix}@example.com");
    let boot_resp = http
        .post(format!("{base_url}/v1/bootstrap/admin"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "email": admin_email, "password": "strongpassword123" }))
        .send()
        .await
        .unwrap();
    assert_eq!(boot_resp.status(), StatusCode::OK);

    let login_resp = http
        .post(format!("{base_url}/v1/auth/login"))
        .json(&json!({ "email": admin_email, "password": "strongpassword123" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let login_body: Value = login_resp.json().await.unwrap();
    let admin_jwt = login_body["token"].as_str().unwrap().to_owned();

    let t1_resp = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(&admin_jwt)
        .json(&json!({ "slug": slug1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(t1_resp.status(), StatusCode::CREATED);
    let t1: Value = t1_resp.json().await.unwrap();
    let t1_id = Uuid::parse_str(t1["id"].as_str().unwrap()).unwrap();
    let t1_uid = t1["uid"].as_str().unwrap().to_owned();
    let t1_db = t1["pg_db_name"].as_str().unwrap().to_owned();
    assert_eq!(t1_db, format!("t_{t1_uid}"));

    let t2_resp = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(&admin_jwt)
        .json(&json!({ "slug": slug2 }))
        .send()
        .await
        .unwrap();
    assert_eq!(t2_resp.status(), StatusCode::CREATED);
    let t2: Value = t2_resp.json().await.unwrap();
    let t2_uid = t2["uid"].as_str().unwrap().to_owned();
    let t2_db = t2["pg_db_name"].as_str().unwrap().to_owned();
    assert_ne!(t1_db, t2_db);

    for db_name in [&t1_db, &t2_db] {
        let mut opts = PgConnectOptions::from_str(&state.config.pg_admin_url).unwrap();
        opts = opts.database(db_name);
        let mut conn = PgConnection::connect_with(&opts).await.unwrap();
        let exts: Vec<String> = sqlx::query_scalar(
            "SELECT extname FROM pg_extension WHERE extname IN ('vector', 'pg_trgm', 'pgcrypto') ORDER BY extname",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        assert_eq!(exts, vec!["pg_trgm", "pgcrypto", "vector"]);
    }

    let role_row = sqlx::query(
        "SELECT password_ciphertext, nonce FROM pg_role_credentials WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(t1_id)
    .bind(format!("u_{t1_uid}__all_ro"))
    .fetch_one(&state.control_pool)
    .await
    .unwrap();
    let ct: Vec<u8> = role_row.get("password_ciphertext");
    let nonce: Vec<u8> = role_row.get("nonce");
    let plain_pw =
        String::from_utf8(state.config.master_key.decrypt(&ct, &nonce).unwrap()).unwrap();
    let mut role_opts = PgConnectOptions::from_str(&state.config.pg_admin_url).unwrap();
    role_opts = role_opts
        .database(&t1_db)
        .username(&format!("u_{t1_uid}__all_ro"))
        .password(&plain_pw);
    let mut role_conn = PgConnection::connect_with(&role_opts).await.unwrap();
    let one: i32 = sqlx::query_scalar("SELECT 1")
        .fetch_one(&mut role_conn)
        .await
        .unwrap();
    assert_eq!(one, 1);
    let create_public_res = sqlx::query("CREATE TABLE public.should_fail (id INT)")
        .execute(&mut role_conn)
        .await;
    assert!(create_public_res.is_err());

    let member_email = format!("member-{suffix}@example.com");
    let add_user_resp = http
        .post(format!("{base_url}/v1/tenants/{slug1}/users"))
        .bearer_auth(&admin_jwt)
        .json(&json!({
            "email": member_email,
            "password": "memberpassword123",
            "role": "member"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(add_user_resp.status(), StatusCode::CREATED);

    let tok_resp = http
        .post(format!("{base_url}/v1/tenants/{slug1}/tokens"))
        .bearer_auth(&admin_jwt)
        .json(&json!({
            "agent_id": "bot1",
            "app_scopes": { "mode": "all" },
            "capabilities": ["db:read", "direct:s3"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), StatusCode::CREATED);
    let tok_body: Value = tok_resp.json().await.unwrap();
    let raw_token = tok_body["token"].as_str().unwrap().to_owned();
    let token_id = tok_body["metadata"]["id"].as_str().unwrap().to_owned();
    assert!(raw_token.starts_with("brv_"));
    assert!(tok_body["s3_access_key"]
        .as_str()
        .unwrap()
        .starts_with("brv_"));
    assert!(tok_body["s3_secret_key"].as_str().unwrap().len() >= 32);

    let ok_t1 = http
        .get(format!("{base_url}/v1/tenants/{slug1}/tokens"))
        .bearer_auth(&raw_token)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_t1.status(), StatusCode::OK);

    let cross_tenant = http
        .get(format!("{base_url}/v1/tenants/{slug2}/tokens"))
        .bearer_auth(&raw_token)
        .send()
        .await
        .unwrap();
    assert_eq!(cross_tenant.status(), StatusCode::FORBIDDEN);

    let cross_audit = http
        .get(format!("{base_url}/v1/tenants/{slug2}/audit"))
        .bearer_auth(&raw_token)
        .send()
        .await
        .unwrap();
    assert_eq!(cross_audit.status(), StatusCode::FORBIDDEN);

    let revoke_resp = http
        .delete(format!("{base_url}/v1/tenants/{slug1}/tokens/{token_id}"))
        .bearer_auth(&admin_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), StatusCode::OK);

    let after_revoke = http
        .get(format!("{base_url}/v1/tenants/{slug1}/tokens"))
        .bearer_auth(&raw_token)
        .send()
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);

    let audit_resp = http
        .get(format!("{base_url}/v1/tenants/{slug1}/audit"))
        .bearer_auth(&admin_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(audit_resp.status(), StatusCode::OK);
    let audit_rows: Vec<Value> = audit_resp.json().await.unwrap();
    let actions: Vec<&str> = audit_rows
        .iter()
        .filter_map(|r| r["action"].as_str())
        .collect();
    assert!(actions.contains(&"tenant_create"));
    assert!(actions.contains(&"tenant_user_add"));
    assert!(actions.contains(&"token_create"));
    assert!(actions.contains(&"token_revoke"));

    assert!(state.config.fs_root.join(&t1_uid).is_dir());
    assert!(state.config.fs_root.join(&t2_uid).is_dir());
    let _ = std::fs::remove_dir_all(&base_dir);
}
