use std::path::PathBuf;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "pui-test-root-key";

async fn spawn_test_server() -> (String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_pui_{run_id}"));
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
        cors_origins: vec!["http://localhost:6623".to_owned()],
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
async fn p_ui_backend_end_to_end() {
    let (base_url, _state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("ui-{suffix}");
    let owner_email = format!("owner_{suffix}@acme.test");
    let member_email = format!("member_{suffix}@acme.test");

    let cors_resp = http
        .request(reqwest::Method::OPTIONS, format!("{base_url}/v1/auth/me"))
        .header("origin", "http://localhost:6623")
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "authorization,if-match")
        .send()
        .await
        .unwrap();
    assert_eq!(cors_resp.status(), StatusCode::OK);
    assert_eq!(
        cors_resp
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:6623")
    );

    let t_resp = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "slug": tenant_slug }))
        .send()
        .await
        .unwrap();
    assert_eq!(t_resp.status(), StatusCode::CREATED);

    for (email, role) in [(&owner_email, "owner"), (&member_email, "member")] {
        let u_resp = http
            .post(format!("{base_url}/v1/tenants/{tenant_slug}/users"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&json!({
                "email": email,
                "password": "password123",
                "role": role,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(u_resp.status(), StatusCode::CREATED);
    }

    let owner_jwt = http
        .post(format!("{base_url}/v1/auth/login"))
        .json(&json!({ "email": owner_email, "password": "password123" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let member_jwt = http
        .post(format!("{base_url}/v1/auth/login"))
        .json(&json!({ "email": member_email, "password": "password123" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let me_resp = http
        .get(format!("{base_url}/v1/auth/me"))
        .header("origin", "http://localhost:6623")
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(me_resp.status(), StatusCode::OK);
    let exposed = me_resp
        .headers()
        .get("access-control-expose-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(exposed.contains("x-total-count"));
    assert!(exposed.contains("etag"));
    let me_body: Value = me_resp.json().await.unwrap();
    assert_eq!(me_body["user"]["email"], owner_email);
    assert_eq!(me_body["tenants"][0]["slug"], tenant_slug);
    assert_eq!(me_body["tenants"][0]["role"], "owner");

    let apply_resp = http
        .post(format!("{base_url}/v1/apps/apply?tenant={tenant_slug}"))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "version": 1,
            "app": { "name": "crm", "description": "UI test CRM" },
            "buckets": [{ "name": "attachments", "public_read": false }],
            "dirs": [{ "path": "reports" }],
            "migrations": [
                {
                    "id": "0001_init",
                    "up": "CREATE TABLE contacts (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), email TEXT NOT NULL UNIQUE, full_name TEXT NOT NULL);\n\
                           CREATE TABLE deals (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), contact_id UUID NOT NULL REFERENCES contacts(id) ON DELETE CASCADE, title TEXT NOT NULL, amount_usd INT NOT NULL, stage TEXT NOT NULL CHECK (stage IN ('lead', 'proposal', 'negotiation', 'won')));",
                    "down": "",
                    "transactional": true
                }
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(apply_resp.status(), StatusCode::OK);

    let schema: Value = http
        .get(format!(
            "{base_url}/v1/apps/crm/db/schema?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let deals_schema = schema["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "deals")
        .unwrap();
    assert_eq!(deals_schema["kind"], "table");
    assert_eq!(deals_schema["foreign_keys"][0]["ref_table"], "contacts");
    assert_eq!(deals_schema["foreign_keys"][0]["on_delete"], "CASCADE");
    let stage_col = deals_schema["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "stage")
        .unwrap();
    assert_eq!(
        stage_col["check_values"],
        json!(["lead", "proposal", "negotiation", "won"])
    );

    let contact: Value = http
        .post(format!(
            "{base_url}/v1/apps/crm/db/tables/contacts?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .json(&json!({ "email": "elena@helios.io", "full_name": "Elena Vance" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let contact_id = contact[0]["id"].as_str().unwrap().to_owned();

    let insert_deals = http
        .post(format!("{base_url}/v1/apps/crm/db/tables/deals?tenant={tenant_slug}"))
        .bearer_auth(&owner_jwt)
        .json(&json!([
            { "contact_id": contact_id, "title": "Helios Fleet", "amount_usd": 85000, "stage": "proposal" },
            { "contact_id": contact_id, "title": "Orbit Enterprise", "amount_usd": 110000, "stage": "negotiation" },
            { "contact_id": contact_id, "title": "Small Trial", "amount_usd": 5000, "stage": "lead" }
        ]))
        .send()
        .await
        .unwrap();
    assert_eq!(insert_deals.status(), StatusCode::CREATED);

    let q_resp: Value = http
        .post(format!(
            "{base_url}/v1/apps/crm/db/tables/deals/query?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "filter": {
                "op": "and",
                "conditions": [
                    { "column": "amount_usd", "op": "gte", "value": 10000 },
                    {
                        "op": "or",
                        "conditions": [
                            { "column": "stage", "op": "eq", "value": "proposal" },
                            { "column": "stage", "op": "eq", "value": "negotiation" }
                        ]
                    }
                ]
            },
            "sort": [{ "column": "amount_usd", "dir": "desc" }],
            "group_by": "stage",
            "aggregates": [
                { "column": "amount_usd", "fn": "sum" },
                { "column": "amount_usd", "fn": "avg" }
            ],
            "include_total": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(q_resp["total"], 2);
    assert_eq!(q_resp["rows"][0]["title"], "Orbit Enterprise");
    assert_eq!(q_resp["aggregates"]["amount_usd:sum"], 195000);
    assert_eq!(q_resp["groups"].as_array().unwrap().len(), 2);

    let distinct: Value = http
        .get(format!(
            "{base_url}/v1/apps/crm/db/tables/deals/distinct/stage?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(distinct["values"].as_array().unwrap().len(), 3);

    let shared_view: Value = http
        .post(format!(
            "{base_url}/v1/apps/crm/ui/views?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "table_name": "deals",
            "name": "Deal board",
            "view_type": "kanban",
            "visibility": "shared",
            "config": { "kanban": { "stackColumn": "stage" } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let shared_view_id = shared_view["id"].as_str().unwrap();

    let personal_view: Value = http
        .post(format!(
            "{base_url}/v1/apps/crm/ui/views?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .json(&json!({
            "table_name": "deals",
            "name": "Priya scratch",
            "view_type": "grid",
            "visibility": "personal"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let personal_view_id = personal_view["id"].as_str().unwrap();

    let member_views: Value = http
        .get(format!(
            "{base_url}/v1/apps/crm/ui/views?tenant={tenant_slug}&table=deals"
        ))
        .bearer_auth(&member_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(member_views.as_array().unwrap().len(), 1);
    assert_eq!(member_views[0]["id"], shared_view_id);

    let member_del_shared = http
        .delete(format!(
            "{base_url}/v1/apps/crm/ui/views/{shared_view_id}?tenant={tenant_slug}"
        ))
        .bearer_auth(&member_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(member_del_shared.status(), StatusCode::FORBIDDEN);

    let owner_del_personal = http
        .delete(format!(
            "{base_url}/v1/apps/crm/ui/views/{personal_view_id}?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(owner_del_personal.status(), StatusCode::NO_CONTENT);

    let saved_q: Value = http
        .post(format!("{base_url}/v1/ui/queries?tenant={tenant_slug}"))
        .bearer_auth(&member_jwt)
        .json(&json!({
            "app_slug": "crm",
            "name": "Pipeline sum",
            "sql": "SELECT SUM(amount_usd) FROM deals",
            "visibility": "shared"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let saved_q_id = saved_q["id"].as_str().unwrap();
    let owner_del_q = http
        .delete(format!(
            "{base_url}/v1/ui/queries/{saved_q_id}?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(owner_del_q.status(), StatusCode::NO_CONTENT);

    let put_fs = http
        .put(format!(
            "{base_url}/v1/apps/crm/fs/file/reports/notes.txt?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .body("0123456789abcdef")
        .send()
        .await
        .unwrap();
    assert_eq!(put_fs.status(), StatusCode::OK);
    let etag1 = put_fs
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let range_resp = http
        .get(format!(
            "{base_url}/v1/apps/crm/fs/file/reports/notes.txt?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .header("range", "bytes=2-5")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(range_resp.text().await.unwrap(), "2345");

    let fs_presign: Value = http
        .post(format!(
            "{base_url}/v1/apps/crm/fs/presign/reports/notes.txt?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .json(&json!({ "method": "GET", "ttl_secs": 300 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let signed_fs_resp = http
        .get(format!(
            "{base_url}{}&download=1",
            fs_presign["path"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(signed_fs_resp.status(), StatusCode::OK);
    assert!(signed_fs_resp
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("attachment"));
    assert_eq!(signed_fs_resp.text().await.unwrap(), "0123456789abcdef");

    let conflict_put = http
        .put(format!(
            "{base_url}/v1/apps/crm/fs/file/reports/notes.txt?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .header("if-match", r#""stale-etag""#)
        .body("overwrite")
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_put.status(), StatusCode::PRECONDITION_FAILED);

    let ok_put = http
        .put(format!(
            "{base_url}/v1/apps/crm/fs/file/reports/notes.txt?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .header("if-match", &etag1)
        .body("updated-content")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_put.status(), StatusCode::OK);

    let rename_resp = http
        .post(format!(
            "{base_url}/v1/apps/crm/fs/rename?tenant={tenant_slug}"
        ))
        .bearer_auth(&owner_jwt)
        .json(&json!({ "from": "reports/notes.txt", "to": "reports/final.txt" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_resp.status(), StatusCode::OK);

    let del_rec = http
        .delete(format!(
            "{base_url}/v1/apps/crm/fs/file/reports?tenant={tenant_slug}&recursive=true"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(del_rec.status(), StatusCode::NO_CONTENT);

    for (key, body) in [
        ("contracts/2026/a.txt", "alpha"),
        ("contracts/2026/b.txt", "beta"),
        ("top.txt", "root"),
    ] {
        let up = http
            .put(format!(
                "{base_url}/v1/apps/crm/blobs/attachments/{key}?tenant={tenant_slug}"
            ))
            .bearer_auth(&owner_jwt)
            .header("content-type", "text/plain")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(up.status(), StatusCode::OK);
    }

    let list_delim: Value = http
        .get(format!(
            "{base_url}/v1/apps/crm/blobs/attachments?tenant={tenant_slug}&delimiter=/"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_delim["common_prefixes"], json!(["contracts/"]));
    assert_eq!(list_delim["objects"].as_array().unwrap().len(), 1);
    assert_eq!(list_delim["objects"][0]["key"], "top.txt");

    let dl_blob = http
        .get(format!(
            "{base_url}/v1/apps/crm/blobs/attachments/top.txt?tenant={tenant_slug}&download=1"
        ))
        .bearer_auth(&owner_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(dl_blob.status(), StatusCode::OK);
    assert!(dl_blob
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("attachment"));

    let _ = std::fs::remove_dir_all(&base_dir);
}
