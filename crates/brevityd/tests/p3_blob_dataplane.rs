use std::path::PathBuf;
use std::time::Duration;

use aws_credential_types::Credentials;
use aws_sdk_s3::config::{BehaviorVersion, Region};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, Delete, ObjectIdentifier};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevity_core::manifest::Manifest;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, build_s3_router, AppState, Config};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p3-test-root-key";

async fn spawn_test_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p3_{run_id}"));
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
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    let http_app = build_router(state.clone());
    tokio::spawn(async move {
        axum::serve(http_listener, http_app).await.unwrap();
    });

    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_app = build_s3_router(state.clone());
    tokio::spawn(async move {
        axum::serve(s3_listener, s3_app).await.unwrap();
    });

    (
        format!("http://{http_addr}"),
        format!("http://{s3_addr}"),
        state,
        base_dir,
    )
}

fn s3_client(endpoint: &str, access_key: &str, secret_key: &str) -> aws_sdk_s3::Client {
    let creds = Credentials::new(access_key, secret_key, None, None, "brevity-test");
    let conf = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new("us-east-1"))
        .endpoint_url(endpoint)
        .credentials_provider(creds)
        .force_path_style(true)
        .build();
    aws_sdk_s3::Client::from_conf(conf)
}

#[tokio::test]
async fn p3_blob_dataplane_end_to_end() {
    let (base_url, s3_url, _state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let t1_slug = format!("p3-acme-{suffix}");
    let t2_slug = format!("p3-globex-{suffix}");

    for slug in [&t1_slug, &t2_slug] {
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
[[buckets]]
name = "attachments"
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
[[buckets]]
name = "receipts"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={t1_slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&crm_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={t1_slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&billing_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={t2_slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&crm_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let t1_tok_body: Value = http
        .post(format!("{base_url}/v1/tenants/{t1_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "blob-bot",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["blob:read", "blob:write", "direct:s3"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t1_token = t1_tok_body["token"].as_str().unwrap().to_owned();
    let t1_token_id = t1_tok_body["metadata"]["id"].as_str().unwrap().to_owned();
    let t1_ak = t1_tok_body["s3_access_key"].as_str().unwrap().to_owned();
    let t1_sk = t1_tok_body["s3_secret_key"].as_str().unwrap().to_owned();

    let t2_tok_body: Value = http
        .post(format!("{base_url}/v1/tenants/{t2_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "t2-bot",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["blob:read", "blob:write", "direct:s3"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t2_ak = t2_tok_body["s3_access_key"].as_str().unwrap().to_owned();
    let t2_sk = t2_tok_body["s3_secret_key"].as_str().unwrap().to_owned();

    let put_resp = http
        .put(format!(
            "{base_url}/v1/apps/crm/blobs/attachments/docs/hello.txt"
        ))
        .bearer_auth(&t1_token)
        .header("content-type", "text/plain")
        .body("hello brevity world")
        .send()
        .await
        .unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);

    let list_resp: Value = http
        .get(format!(
            "{base_url}/v1/apps/crm/blobs/attachments?prefix=docs/"
        ))
        .bearer_auth(&t1_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_resp["objects"].as_array().unwrap().len(), 1);
    assert_eq!(list_resp["objects"][0]["key"], "docs/hello.txt");

    let head_resp = http
        .head(format!(
            "{base_url}/v1/apps/crm/blobs/attachments/docs/hello.txt"
        ))
        .bearer_auth(&t1_token)
        .send()
        .await
        .unwrap();
    assert_eq!(head_resp.status(), StatusCode::OK);
    assert_eq!(
        head_resp
            .headers()
            .get("content-length")
            .unwrap()
            .to_str()
            .unwrap(),
        "19"
    );

    let range_resp = http
        .get(format!(
            "{base_url}/v1/apps/crm/blobs/attachments/docs/hello.txt"
        ))
        .bearer_auth(&t1_token)
        .header("range", "bytes=0-4")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(range_resp.text().await.unwrap(), "hello");

    let presign_resp: Value = http
        .post(format!(
            "{base_url}/v1/apps/crm/blobs/attachments/docs/hello.txt/presign"
        ))
        .bearer_auth(&t1_token)
        .json(&json!({ "method": "GET", "ttl_secs": 1 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let presign_path = presign_resp["path"].as_str().unwrap();
    let unauth_get = http
        .get(format!("{base_url}{presign_path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_get.status(), StatusCode::OK);
    assert_eq!(unauth_get.text().await.unwrap(), "hello brevity world");

    tokio::time::sleep(Duration::from_secs(2)).await;
    let expired_get = http
        .get(format!("{base_url}{presign_path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(expired_get.status(), StatusCode::UNAUTHORIZED);

    let s3_t1 = s3_client(&s3_url, &t1_ak, &t1_sk);
    let s3_t2 = s3_client(&s3_url, &t2_ak, &t2_sk);

    let buckets_out = s3_t1.list_buckets().send().await.unwrap();
    let names: Vec<String> = buckets_out
        .buckets()
        .iter()
        .filter_map(|b| b.name().map(ToOwned::to_owned))
        .collect();
    assert_eq!(names, vec!["crm--attachments"]);

    s3_t1
        .head_bucket()
        .bucket("crm--attachments")
        .send()
        .await
        .unwrap();

    s3_t1
        .put_object()
        .bucket("crm--attachments")
        .key("sdk/item.txt")
        .body(ByteStream::from_static(b"from-aws-sdk-s3"))
        .send()
        .await
        .unwrap();

    let got = s3_t1
        .get_object()
        .bucket("crm--attachments")
        .key("sdk/item.txt")
        .send()
        .await
        .unwrap();
    let got_bytes = got.body.collect().await.unwrap().into_bytes();
    assert_eq!(got_bytes.as_ref(), b"from-aws-sdk-s3");

    let t2_list = s3_t2
        .list_objects_v2()
        .bucket("crm--attachments")
        .send()
        .await
        .unwrap();
    assert!(t2_list.contents().is_empty());

    let denied_app = s3_t1
        .list_objects_v2()
        .bucket("billing--receipts")
        .send()
        .await;
    assert!(denied_app.is_err());

    let create_mp = s3_t1
        .create_multipart_upload()
        .bucket("crm--attachments")
        .key("sdk/multi.bin")
        .send()
        .await
        .unwrap();
    let upload_id = create_mp.upload_id().unwrap().to_owned();
    let part1_data = vec![b'A'; 5 * 1024 * 1024];
    let part2_data = b"tail-bytes".to_vec();
    let p1 = s3_t1
        .upload_part()
        .bucket("crm--attachments")
        .key("sdk/multi.bin")
        .upload_id(&upload_id)
        .part_number(1)
        .body(ByteStream::from(part1_data.clone()))
        .send()
        .await
        .unwrap();
    let p2 = s3_t1
        .upload_part()
        .bucket("crm--attachments")
        .key("sdk/multi.bin")
        .upload_id(&upload_id)
        .part_number(2)
        .body(ByteStream::from(part2_data.clone()))
        .send()
        .await
        .unwrap();
    let completed = CompletedMultipartUpload::builder()
        .parts(
            CompletedPart::builder()
                .part_number(1)
                .e_tag(p1.e_tag().unwrap())
                .build(),
        )
        .parts(
            CompletedPart::builder()
                .part_number(2)
                .e_tag(p2.e_tag().unwrap())
                .build(),
        )
        .build();
    s3_t1
        .complete_multipart_upload()
        .bucket("crm--attachments")
        .key("sdk/multi.bin")
        .upload_id(&upload_id)
        .multipart_upload(completed)
        .send()
        .await
        .unwrap();

    let mp_head = s3_t1
        .head_object()
        .bucket("crm--attachments")
        .key("sdk/multi.bin")
        .send()
        .await
        .unwrap();
    assert_eq!(
        mp_head.content_length(),
        Some((part1_data.len() + part2_data.len()) as i64)
    );

    s3_t1
        .delete_objects()
        .bucket("crm--attachments")
        .delete(
            Delete::builder()
                .objects(
                    ObjectIdentifier::builder()
                        .key("sdk/item.txt")
                        .build()
                        .unwrap(),
                )
                .objects(
                    ObjectIdentifier::builder()
                        .key("sdk/multi.bin")
                        .build()
                        .unwrap(),
                )
                .build()
                .unwrap(),
        )
        .send()
        .await
        .unwrap();

    assert_eq!(
        http.delete(format!(
            "{base_url}/v1/apps/crm/blobs/attachments/docs/hello.txt"
        ))
        .bearer_auth(&t1_token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::NO_CONTENT
    );

    assert_eq!(
        http.delete(format!(
            "{base_url}/v1/tenants/{t1_slug}/tokens/{t1_token_id}"
        ))
        .bearer_auth(TEST_ROOT_KEY)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );

    let after_revoke = s3_t1.list_buckets().send().await;
    assert!(after_revoke.is_err());

    let _ = std::fs::remove_dir_all(&base_dir);
}
