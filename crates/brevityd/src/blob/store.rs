use std::path::PathBuf;

use chrono::Utc;
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::{Body, Method, Response, Url};
use serde::Serialize;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, BucketName, TenantUid};
use brevity_core::manifest::{BucketSpec, DirSpec, RepoSpec};
use brevity_core::provisioner::{BoxFuture, ResourceProvisioner};

use crate::blob::sigv4::{canonical_query_string, sign_request, uri_encode_path};
use crate::code::git::provision_app_repos;
use crate::config::Config;
use crate::fs::jail::provision_app_dirs;

const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

#[derive(Debug, Clone)]
pub struct BlobStore {
    http: reqwest::Client,
    endpoint: String,
    host: String,
    backing_bucket: String,
    access_key: String,
    secret_key: String,
    region: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListedObject {
    pub key: String,
    pub size: u64,
    pub etag: String,
    pub last_modified: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListResult {
    pub objects: Vec<ListedObject>,
    pub common_prefixes: Vec<String>,
    pub is_truncated: bool,
    pub next_cursor: Option<String>,
}

impl BlobStore {
    pub fn from_config(config: &Config) -> Result<Self, BrevityError> {
        let endpoint = config.s3_endpoint.trim_end_matches('/').to_owned();
        let parsed = Url::parse(&endpoint)
            .map_err(|e| BrevityError::Validation(format!("invalid s3 endpoint: {e}")))?;
        let host = match (parsed.host_str(), parsed.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_owned(),
            _ => return Err(BrevityError::Validation("missing s3 host".to_owned())),
        };
        let http = reqwest::Client::builder()
            .build()
            .map_err(|e| BrevityError::Internal(format!("blob http client init: {e}")))?;
        Ok(Self {
            http,
            endpoint,
            host,
            backing_bucket: config.s3_bucket.clone(),
            access_key: config.s3_access_key.clone(),
            secret_key: config.s3_secret_key.clone(),
            region: config.s3_region.clone(),
        })
    }

    pub fn backing_prefix(tenant_uid: &TenantUid, app: &AppSlug, bucket: &BucketName) -> String {
        format!("{}/", tenant_uid.s3_prefix(app, bucket))
    }

    pub fn backing_key(
        tenant_uid: &TenantUid,
        app: &AppSlug,
        bucket: &BucketName,
        object_key: &str,
    ) -> String {
        let trimmed = object_key.trim_start_matches('/');
        format!("{}/{}", tenant_uid.s3_prefix(app, bucket), trimmed)
    }

    pub async fn head_backing_bucket(&self) -> Result<(), BrevityError> {
        let resp = self.send_signed(Method::HEAD, None, &[], &[], None).await?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(BrevityError::Internal(format!(
                "backing s3 bucket '{}' unavailable: HTTP {}",
                self.backing_bucket,
                resp.status()
            )))
        }
    }

    pub async fn send_signed(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(String, String)],
        extra_headers: &[(&str, String)],
        body: Option<Body>,
    ) -> Result<Response, BrevityError> {
        let raw_path = match key {
            Some(k) => format!("/{}/{}", self.backing_bucket, k.trim_start_matches('/')),
            None => format!("/{}", self.backing_bucket),
        };
        let canonical_uri = uri_encode_path(&raw_path);
        let qs = canonical_query_string(query);
        let url = if qs.is_empty() {
            format!("{}{}", self.endpoint, canonical_uri)
        } else {
            format!("{}{}?{}", self.endpoint, canonical_uri, qs)
        };
        let signed = sign_request(
            method.as_str(),
            &self.host,
            &canonical_uri,
            query,
            UNSIGNED_PAYLOAD,
            &self.access_key,
            &self.secret_key,
            &self.region,
            Utc::now(),
        )?;

        let mut req = self
            .http
            .request(method, &url)
            .header("host", &self.host)
            .header("x-amz-date", signed.amz_date)
            .header("x-amz-content-sha256", signed.payload_hash)
            .header("authorization", signed.authorization);
        for (k, v) in extra_headers {
            req = req.header(*k, v.as_str());
        }
        if let Some(b) = body {
            req = req.body(b);
        }
        req.send()
            .await
            .map_err(|e| BrevityError::Internal(format!("backing s3 request failed: {e}")))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn list_objects(
        &self,
        tenant_uid: &TenantUid,
        app: &AppSlug,
        bucket: &BucketName,
        prefix: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
        delimiter: Option<&str>,
    ) -> Result<ListResult, BrevityError> {
        let base_prefix = Self::backing_prefix(tenant_uid, app, bucket);
        let full_prefix = match prefix {
            Some(p) if !p.is_empty() => format!("{base_prefix}{}", p.trim_start_matches('/')),
            _ => base_prefix.clone(),
        };
        let mut query = vec![
            ("list-type".to_owned(), "2".to_owned()),
            ("prefix".to_owned(), full_prefix),
        ];
        if let Some(token) = cursor.filter(|s| !s.is_empty()) {
            query.push(("continuation-token".to_owned(), token.to_owned()));
        }
        if let Some(max) = limit {
            query.push(("max-keys".to_owned(), max.clamp(1, 1000).to_string()));
        }
        if let Some(delim) = delimiter.filter(|s| !s.is_empty()) {
            query.push(("delimiter".to_owned(), delim.to_owned()));
        }

        let resp = self
            .send_signed(Method::GET, None, &query, &[], None)
            .await?;
        let status = resp.status();
        let xml = resp
            .text()
            .await
            .map_err(|e| BrevityError::Internal(format!("read s3 list response: {e}")))?;
        if !status.is_success() {
            return Err(BrevityError::Internal(format!(
                "backing s3 list failed ({status}): {xml}"
            )));
        }

        parse_list_v2_xml(&xml, &base_prefix)
    }
}

fn parse_list_v2_xml(xml: &str, base_prefix: &str) -> Result<ListResult, BrevityError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut objects = Vec::new();
    let mut common_prefixes = Vec::new();
    let mut is_truncated = false;
    let mut next_cursor = None;

    let mut in_contents = false;
    let mut in_common_prefix = false;
    let mut current_tag = String::new();
    let mut cur_key = String::new();
    let mut cur_size = 0u64;
    let mut cur_etag = String::new();
    let mut cur_lm = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if name == "Contents" {
                    in_contents = true;
                    cur_key.clear();
                    cur_size = 0;
                    cur_etag.clear();
                    cur_lm.clear();
                } else if name == "CommonPrefixes" {
                    in_common_prefix = true;
                }
                current_tag = name;
            }
            Ok(Event::Text(e)) => {
                let text = e
                    .unescape()
                    .map_err(|err| BrevityError::Internal(format!("xml unescape: {err}")))?
                    .into_owned();
                if in_contents {
                    match current_tag.as_str() {
                        "Key" => cur_key = text,
                        "Size" => cur_size = text.parse().unwrap_or(0),
                        "ETag" => cur_etag = text,
                        "LastModified" => cur_lm = text,
                        _ => {}
                    }
                } else if in_common_prefix && current_tag == "Prefix" {
                    let stripped = text.strip_prefix(base_prefix).unwrap_or(&text).to_owned();
                    common_prefixes.push(stripped);
                } else {
                    match current_tag.as_str() {
                        "IsTruncated" => is_truncated = text == "true",
                        "NextContinuationToken" => next_cursor = Some(text),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if name == "Contents" {
                    in_contents = false;
                    let stripped = cur_key
                        .strip_prefix(base_prefix)
                        .unwrap_or(&cur_key)
                        .to_owned();
                    objects.push(ListedObject {
                        key: stripped,
                        size: cur_size,
                        etag: cur_etag.clone(),
                        last_modified: cur_lm.clone(),
                    });
                } else if name == "CommonPrefixes" {
                    in_common_prefix = false;
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(BrevityError::Internal(format!("xml parse error: {e}"))),
            _ => {}
        }
    }

    Ok(ListResult {
        objects,
        common_prefixes,
        is_truncated,
        next_cursor,
    })
}

pub struct BackingResourceProvisioner {
    blob_store: BlobStore,
    fs_root: PathBuf,
    git_root: PathBuf,
    git_bin: String,
}

impl BackingResourceProvisioner {
    pub fn new(
        blob_store: BlobStore,
        fs_root: PathBuf,
        git_root: PathBuf,
        git_bin: String,
    ) -> Self {
        Self {
            blob_store,
            fs_root,
            git_root,
            git_bin,
        }
    }
}

impl ResourceProvisioner for BackingResourceProvisioner {
    fn provision_buckets<'a>(
        &'a self,
        _tenant_uid: &'a TenantUid,
        _app: &'a AppSlug,
        buckets: &'a [BucketSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>> {
        Box::pin(async move {
            if !buckets.is_empty() {
                self.blob_store.head_backing_bucket().await?;
            }
            Ok(())
        })
    }

    fn provision_dirs<'a>(
        &'a self,
        tenant_uid: &'a TenantUid,
        app: &'a AppSlug,
        dirs: &'a [DirSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>> {
        Box::pin(async move { provision_app_dirs(&self.fs_root, tenant_uid, app, dirs) })
    }

    fn provision_repos<'a>(
        &'a self,
        tenant_uid: &'a TenantUid,
        app: &'a AppSlug,
        repos: &'a [RepoSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>> {
        Box::pin(async move {
            provision_app_repos(&self.git_root, &self.git_bin, tenant_uid, app, repos).await
        })
    }
}
