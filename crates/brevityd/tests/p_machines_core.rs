use std::path::PathBuf;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tokio_stream::StreamExt;
use tonic::metadata::MetadataValue;
use tonic::transport::Endpoint;
use tonic::Request;
use uuid::Uuid;

use brevity_proto::machine::machine_service_client::MachineServiceClient;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevity_proto::machine::{
    machine_frame, server_frame, CapabilitiesUpdate, FsRootInfo, GracefulShutdown, Hello,
    MachineFrame, ServiceInfo,
};
use brevityd::control::crypto::MasterKey;
use brevityd::machines::reaper::{reap_expired_ephemeral, reconcile_online_on_startup};
use brevityd::{build_router, AppState, Config, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-core-root-key";

async fn spawn_test_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p_mach_{run_id}"));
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

    let grpc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let grpc_addr = grpc_listener.local_addr().unwrap();
    let machine_svc = MachineGrpcService::new(state.clone());
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(
                MachineServiceServer::new(machine_svc).max_decoding_message_size(16 * 1024 * 1024),
            )
            .serve_with_incoming(TcpListenerStream::new(grpc_listener))
            .await
            .unwrap();
    });

    (
        format!("http://{http_addr}"),
        format!("http://{grpc_addr}"),
        state,
        base_dir,
    )
}

async fn connect_machine_stream(
    grpc_url: &str,
    credential: &str,
    hello: Hello,
) -> (
    mpsc::Sender<MachineFrame>,
    tonic::Streaming<brevity_proto::machine::ServerFrame>,
) {
    let channel = Endpoint::from_shared(grpc_url.to_owned())
        .unwrap()
        .connect()
        .await
        .unwrap();
    let mut client = MachineServiceClient::new(channel);
    let (tx, rx) = mpsc::channel::<MachineFrame>(32);
    tx.send(MachineFrame {
        body: Some(machine_frame::Body::Hello(hello)),
    })
    .await
    .unwrap();
    let mut req = Request::new(ReceiverStream::new(rx));
    req.metadata_mut().insert(
        "authorization",
        MetadataValue::try_from(format!("Bearer {credential}")).unwrap(),
    );
    let mut inbound = client.session(req).await.unwrap().into_inner();
    let first = inbound.next().await.unwrap().unwrap();
    assert!(matches!(first.body, Some(server_frame::Body::Welcome(_))));
    (tx, inbound)
}

#[tokio::test]
async fn p_machines_core_end_to_end() {
    let (http_url, grpc_url, state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let t1_slug = format!("mcore-a-{suffix}");
    let t2_slug = format!("mcore-b-{suffix}");

    let owner_email = format!("owner-{suffix}@example.com");
    let member_email = format!("member-{suffix}@example.com");

    let boot = http
        .post(format!("{http_url}/v1/bootstrap/admin"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "email": owner_email, "password": "strongpassword123" }))
        .send()
        .await
        .unwrap();
    assert_eq!(boot.status(), StatusCode::OK);
    let owner_jwt = boot.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let t1_resp = http
        .post(format!("{http_url}/v1/tenants"))
        .bearer_auth(&owner_jwt)
        .json(&json!({ "slug": t1_slug }))
        .send()
        .await
        .unwrap();
    assert_eq!(t1_resp.status(), StatusCode::CREATED);
    let t1_id = Uuid::parse_str(
        t1_resp.json::<Value>().await.unwrap()["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    let t2_resp = http
        .post(format!("{http_url}/v1/tenants"))
        .bearer_auth(&owner_jwt)
        .json(&json!({ "slug": t2_slug }))
        .send()
        .await
        .unwrap();
    assert_eq!(t2_resp.status(), StatusCode::CREATED);
    let t2_id = Uuid::parse_str(
        t2_resp.json::<Value>().await.unwrap()["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    let add_member = http
        .post(format!("{http_url}/v1/tenants/{t1_slug}/users"))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "email": member_email,
            "password": "memberpassword123",
            "role": "member"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(add_member.status(), StatusCode::CREATED);
    let member_login = http
        .post(format!("{http_url}/v1/auth/login"))
        .json(&json!({ "email": member_email, "password": "memberpassword123" }))
        .send()
        .await
        .unwrap();
    let member_jwt = member_login.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let jt_resp = http
        .post(format!("{http_url}/v1/tenants/{t1_slug}/machine-tokens"))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "name": "single-use-pc",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "forced_tags": ["personal"],
            "max_uses": 1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(jt_resp.status(), StatusCode::CREATED);
    let join_token = jt_resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(join_token.starts_with("brv_join_"));

    let join_on_apps = http
        .get(format!("{http_url}/v1/apps"))
        .bearer_auth(&join_token)
        .send()
        .await
        .unwrap();
    assert_eq!(join_on_apps.status(), StatusCode::FORBIDDEN);

    let widen_resp = http
        .post(format!("{http_url}/v1/machines/enroll"))
        .bearer_auth(&join_token)
        .json(&json!({
            "slug": "dev-pc",
            "app_scopes": { "mode": "all" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(widen_resp.status(), StatusCode::FORBIDDEN);

    let enroll_resp = http
        .post(format!("{http_url}/v1/machines/enroll"))
        .bearer_auth(&join_token)
        .json(&json!({
            "slug": "dev-pc",
            "hostname": "dev-host",
            "os": "linux",
            "arch": "x86_64",
            "tags": ["gpu"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(enroll_resp.status(), StatusCode::CREATED);
    let enroll_body: Value = enroll_resp.json().await.unwrap();
    let mach_cred = enroll_body["credential"].as_str().unwrap().to_owned();
    let mach_id = Uuid::parse_str(enroll_body["machine_id"].as_str().unwrap()).unwrap();
    assert!(mach_cred.starts_with("brv_mach_"));

    let second_use = http
        .post(format!("{http_url}/v1/machines/enroll"))
        .bearer_auth(&join_token)
        .json(&json!({ "slug": "dev-pc-2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(second_use.status(), StatusCode::FORBIDDEN);

    let mach_on_tenants = http
        .get(format!("{http_url}/v1/tenants"))
        .bearer_auth(&mach_cred)
        .send()
        .await
        .unwrap();
    assert_eq!(mach_on_tenants.status(), StatusCode::FORBIDDEN);

    let offline_ping = http
        .post(format!(
            "{http_url}/v1/machines/dev-pc/ping?tenant={t1_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(offline_ping.status(), StatusCode::SERVICE_UNAVAILABLE);
    let offline_body: Value = offline_ping.json().await.unwrap();
    assert_eq!(offline_body["code"], "machine_offline");

    let wait_http = http.clone();
    let wait_url = format!("{http_url}/v1/machines/dev-pc/ping?tenant={t1_slug}&wait=5");
    let wait_jwt = owner_jwt.clone();
    let wait_task = tokio::spawn(async move {
        wait_http
            .post(wait_url)
            .bearer_auth(wait_jwt)
            .send()
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(150)).await;

    let (tx1, mut inbound1) = connect_machine_stream(
        &grpc_url,
        &mach_cred,
        Hello {
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            hostname: "dev-host".to_owned(),
            agent_version: "0.1.1".to_owned(),
            tags: vec!["gpu".to_owned()],
            apps_json: r#"{"mode":"list","apps":["crm"]}"#.to_owned(),
            offered_capabilities: vec!["machine:read".to_owned()],
            fs_roots: vec![],
            services: vec![],
            system_info_json: r#"{"cpu_cores":8,"memory_mb":16384}"#.to_owned(),
        },
    )
    .await;

    let wait_resp = wait_task.await.unwrap();
    assert_eq!(wait_resp.status(), StatusCode::OK);

    tx1.send(MachineFrame {
        body: Some(machine_frame::Body::CapabilitiesUpdate(
            CapabilitiesUpdate {
                tags: vec!["gpu".to_owned(), "personal".to_owned()],
                apps_json: r#"{"mode":"list","apps":["crm"]}"#.to_owned(),
                offered_capabilities: vec![
                    "machine:read".to_owned(),
                    "machine:fs:read".to_owned(),
                    "machine:exec".to_owned(),
                ],
                fs_roots: vec![FsRootInfo {
                    name: "work".to_owned(),
                    read_only: false,
                }],
                services: vec![ServiceInfo {
                    name: "cdp".to_owned(),
                    protocol: "tcp".to_owned(),
                    builtin: true,
                }],
                system_info_json: r#"{"cpu_cores":8,"memory_mb":16384}"#.to_owned(),
            },
        )),
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;

    let detail: Value = http
        .get(format!("{http_url}/v1/machines/dev-pc?tenant={t1_slug}"))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail["status"], "online");
    assert_eq!(detail["system_info"]["cpu_cores"], 8);
    let caps = detail["offered_capabilities"].as_array().unwrap();
    assert!(caps.iter().any(|c| c == "machine:exec"));

    let (tx2, mut inbound2) = connect_machine_stream(
        &grpc_url,
        &mach_cred,
        Hello {
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            hostname: "dev-host".to_owned(),
            agent_version: "0.1.1".to_owned(),
            tags: vec!["gpu".to_owned(), "personal".to_owned()],
            apps_json: r#"{"mode":"list","apps":["crm"]}"#.to_owned(),
            offered_capabilities: vec!["machine:read".to_owned(), "machine:exec".to_owned()],
            fs_roots: vec![],
            services: vec![],
            system_info_json: r#"{"cpu_cores":8}"#.to_owned(),
        },
    )
    .await;
    drop(tx1);
    let _ = inbound1.next().await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let after_dup: Value = http
        .get(format!("{http_url}/v1/machines/dev-pc?tenant={t1_slug}"))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_dup["status"], "online");

    let tok_crm = mint_agent_token(
        &http,
        &http_url,
        &owner_jwt,
        &t1_slug,
        "agent-a",
        json!({"mode":"list","apps":["crm"]}),
        json!({"mode":"inherit_apps"}),
        vec!["machine:read", "machine:lease"],
    )
    .await;
    let tok_billing = mint_agent_token(
        &http,
        &http_url,
        &owner_jwt,
        &t1_slug,
        "agent-billing",
        json!({"mode":"list","apps":["billing"]}),
        json!({"mode":"inherit_apps"}),
        vec!["machine:read"],
    )
    .await;
    let tok_tags = mint_agent_token(
        &http,
        &http_url,
        &owner_jwt,
        &t1_slug,
        "agent-b",
        json!({"mode":"list","apps":["billing"]}),
        json!({"mode":"tags","tags":["gpu","personal"]}),
        vec!["machine:read", "machine:lease"],
    )
    .await;
    let tok_t2 = mint_agent_token(
        &http,
        &http_url,
        &owner_jwt,
        &t2_slug,
        "agent-t2",
        json!({"mode":"all"}),
        json!({"mode":"all"}),
        vec!["machine:read"],
    )
    .await;

    let list_crm: Value = http
        .get(format!("{http_url}/v1/machines"))
        .bearer_auth(&tok_crm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_crm.as_array().unwrap().len(), 1);

    let list_billing: Value = http
        .get(format!("{http_url}/v1/machines"))
        .bearer_auth(&tok_billing)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_billing.as_array().unwrap().len(), 0);

    let list_tags: Value = http
        .get(format!("{http_url}/v1/machines"))
        .bearer_auth(&tok_tags)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_tags.as_array().unwrap().len(), 1);

    let t2_get = http
        .get(format!("{http_url}/v1/machines/dev-pc"))
        .bearer_auth(&tok_t2)
        .send()
        .await
        .unwrap();
    assert_eq!(t2_get.status(), StatusCode::NOT_FOUND);

    let lease_a = http
        .post(format!("{http_url}/v1/machines/dev-pc/leases"))
        .bearer_auth(&tok_crm)
        .json(&json!({ "surface": "screen", "ttl_secs": 120, "reason": "gui flow" }))
        .send()
        .await
        .unwrap();
    assert_eq!(lease_a.status(), StatusCode::CREATED);

    let renew_a = http
        .post(format!("{http_url}/v1/machines/dev-pc/leases"))
        .bearer_auth(&tok_crm)
        .json(&json!({ "surface": "screen", "ttl_secs": 180, "reason": "still running" }))
        .send()
        .await
        .unwrap();
    assert_eq!(renew_a.status(), StatusCode::CREATED);

    let conflict_b = http
        .post(format!("{http_url}/v1/machines/dev-pc/leases"))
        .bearer_auth(&tok_tags)
        .json(&json!({ "surface": "screen", "ttl_secs": 60 }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_b.status(), StatusCode::CONFLICT);
    let conflict_body: Value = conflict_b.json().await.unwrap();
    assert_eq!(conflict_body["code"], "machine_leased");
    assert_eq!(conflict_body["holder_agent_id"], "agent-a");

    let member_force = http
        .delete(format!(
            "{http_url}/v1/machines/dev-pc/leases/screen?tenant={t1_slug}&force=true"
        ))
        .bearer_auth(&member_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(member_force.status(), StatusCode::FORBIDDEN);

    let owner_force = http
        .delete(format!(
            "{http_url}/v1/machines/dev-pc/leases/screen?tenant={t1_slug}&force=true"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(owner_force.status(), StatusCode::NO_CONTENT);

    let revoke_resp = http
        .delete(format!("{http_url}/v1/machines/dev-pc?tenant={t1_slug}"))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), StatusCode::OK);
    let rev_frame = tokio::time::timeout(Duration::from_secs(2), inbound2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        rev_frame.body,
        Some(server_frame::Body::Revoked(_))
    ));
    drop(tx2);

    let audit_rows: Value = http
        .get(format!("{http_url}/v1/tenants/{t1_slug}/audit?limit=50"))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(audit_rows.as_array().unwrap().iter().any(|row| {
        row["surface"] == "machine_control"
            && row["action"] == "machine_revoke"
            && row["resource"] == "dev-pc"
    }));

    let eph_jt = http
        .post(format!("{http_url}/v1/tenants/{t1_slug}/machine-tokens"))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "name": "ephemeral-pool",
            "ephemeral_only": true,
            "max_uses": 5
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

    let eph1 = http
        .post(format!("{http_url}/v1/machines/enroll"))
        .bearer_auth(&eph_jt)
        .json(&json!({
            "slug": "worker",
            "ephemeral": true,
            "ephemeral_grace_secs": 0
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let eph1_cred = eph1["credential"].as_str().unwrap().to_owned();
    let eph1_slug = eph1["slug"].as_str().unwrap().to_owned();
    let (eph1_tx, _eph1_in) = connect_machine_stream(
        &grpc_url,
        &eph1_cred,
        Hello {
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            hostname: "w1".to_owned(),
            agent_version: "0.1.1".to_owned(),
            tags: vec![],
            apps_json: r#"{"mode":"all"}"#.to_owned(),
            offered_capabilities: vec!["machine:read".to_owned()],
            fs_roots: vec![],
            services: vec![],
            system_info_json: "{}".to_owned(),
        },
    )
    .await;
    eph1_tx
        .send(MachineFrame {
            body: Some(machine_frame::Body::GracefulShutdown(GracefulShutdown {
                remove_if_ephemeral: true,
            })),
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let eph1_check = http
        .get(format!(
            "{http_url}/v1/machines/{eph1_slug}?tenant={t1_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(eph1_check.status(), StatusCode::NOT_FOUND);

    let eph2 = http
        .post(format!("{http_url}/v1/machines/enroll"))
        .bearer_auth(&eph_jt)
        .json(&json!({
            "slug": "worker-crash",
            "ephemeral": true,
            "ephemeral_grace_secs": 0
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let eph2_cred = eph2["credential"].as_str().unwrap().to_owned();
    let eph2_slug = eph2["slug"].as_str().unwrap().to_owned();
    let (eph2_tx, eph2_in) = connect_machine_stream(
        &grpc_url,
        &eph2_cred,
        Hello {
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            hostname: "w2".to_owned(),
            agent_version: "0.1.1".to_owned(),
            tags: vec![],
            apps_json: r#"{"mode":"all"}"#.to_owned(),
            offered_capabilities: vec!["machine:read".to_owned()],
            fs_roots: vec![],
            services: vec![],
            system_info_json: "{}".to_owned(),
        },
    )
    .await;
    drop(eph2_tx);
    drop(eph2_in);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let reaped = reap_expired_ephemeral(&state.control_pool).await.unwrap();
    assert!(reaped >= 1);
    let eph2_check = http
        .get(format!(
            "{http_url}/v1/machines/{eph2_slug}?tenant={t1_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(eph2_check.status(), StatusCode::NOT_FOUND);

    let eph3 = http
        .post(format!("{http_url}/v1/machines/enroll"))
        .bearer_auth(&eph_jt)
        .json(&json!({
            "slug": "worker-reconcile",
            "ephemeral": true,
            "ephemeral_grace_secs": 60
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let eph3_id = Uuid::parse_str(eph3["machine_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE machines SET status = 'online' WHERE id = $1")
        .bind(eph3_id)
        .execute(&state.control_pool)
        .await
        .unwrap();
    reconcile_online_on_startup(&state.control_pool)
        .await
        .unwrap();
    let eph3_status: String = sqlx::query_scalar("SELECT status FROM machines WHERE id = $1")
        .bind(eph3_id)
        .fetch_one(&state.control_pool)
        .await
        .unwrap();
    assert_eq!(eph3_status, "offline");

    let _ = mach_id;
    let _ = sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(t1_id)
        .bind(t2_id)
        .execute(&state.control_pool)
        .await;
    let _ = std::fs::remove_dir_all(&base_dir);
}

#[allow(clippy::too_many_arguments)]
async fn mint_agent_token(
    http: &Client,
    http_url: &str,
    jwt: &str,
    tenant_slug: &str,
    agent_id: &str,
    app_scopes: Value,
    machine_scopes: Value,
    caps: Vec<&str>,
) -> String {
    let resp = http
        .post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(jwt)
        .json(&json!({
            "agent_id": agent_id,
            "app_scopes": app_scopes,
            "machine_scopes": machine_scopes,
            "capabilities": caps,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    resp.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned()
}
