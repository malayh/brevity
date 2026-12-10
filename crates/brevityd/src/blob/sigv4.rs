use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use brevity_core::error::BrevityError;

type HmacSha256 = Hmac<Sha256>;

const AWS_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

const AWS_PATH_ENCODE_SET: &AsciiSet = &AWS_ENCODE_SET.remove(b'/');

pub fn uri_encode(input: &str) -> String {
    utf8_percent_encode(input, AWS_ENCODE_SET).to_string()
}

pub fn uri_encode_path(input: &str) -> String {
    utf8_percent_encode(input, AWS_PATH_ENCODE_SET).to_string()
}

pub fn canonical_query_string(params: &[(String, String)]) -> String {
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (uri_encode(k), uri_encode(v)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

pub struct SignedHeaders {
    pub amz_date: String,
    pub payload_hash: String,
    pub authorization: String,
}

#[allow(clippy::too_many_arguments)]
pub fn sign_request(
    method: &str,
    host: &str,
    canonical_uri: &str,
    query_params: &[(String, String)],
    payload_hash: &str,
    access_key: &str,
    secret_key: &str,
    region: &str,
    now: DateTime<Utc>,
) -> Result<SignedHeaders, BrevityError> {
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();
    let canonical_query = canonical_query_string(query_params);
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_headers =
        format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n");
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let canonical_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));
    let scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{canonical_hash}");
    let signing_key = derive_signing_key(secret_key, &date_stamp, region, "s3")?;
    let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes())?);
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    Ok(SignedHeaders {
        amz_date,
        payload_hash: payload_hash.to_owned(),
        authorization,
    })
}

#[derive(Debug, Clone)]
pub struct ParsedSigV4 {
    pub access_key: String,
    pub date_stamp: String,
    pub region: String,
    pub service: String,
    pub amz_date: String,
    pub signed_headers: Vec<String>,
    pub signature: String,
    pub is_presigned_query: bool,
}

pub fn parse_incoming_sigv4(
    headers: &HeaderMap,
    query_params: &[(String, String)],
) -> Result<ParsedSigV4, BrevityError> {
    if let Some(auth_val) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        let rest = auth_val.strip_prefix("AWS4-HMAC-SHA256 ").ok_or_else(|| {
            BrevityError::Unauthorized("unsupported authorization scheme".to_owned())
        })?;
        let mut credential = None;
        let mut signed_headers = None;
        let mut signature = None;
        for part in rest.split(',') {
            let trimmed = part.trim();
            if let Some(v) = trimmed.strip_prefix("Credential=") {
                credential = Some(v);
            } else if let Some(v) = trimmed.strip_prefix("SignedHeaders=") {
                signed_headers = Some(v);
            } else if let Some(v) = trimmed.strip_prefix("Signature=") {
                signature = Some(v);
            }
        }
        let cred = credential
            .ok_or_else(|| BrevityError::Unauthorized("missing SigV4 Credential".to_owned()))?;
        let (access_key, date_stamp, region, service) = split_credential(cred)?;
        let amz_date = headers
            .get("x-amz-date")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| BrevityError::Unauthorized("missing x-amz-date header".to_owned()))?
            .to_owned();
        let sh: Vec<String> = signed_headers
            .ok_or_else(|| BrevityError::Unauthorized("missing SignedHeaders".to_owned()))?
            .split(';')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let sig = signature
            .ok_or_else(|| BrevityError::Unauthorized("missing SigV4 Signature".to_owned()))?
            .to_ascii_lowercase();
        return Ok(ParsedSigV4 {
            access_key,
            date_stamp,
            region,
            service,
            amz_date,
            signed_headers: sh,
            signature: sig,
            is_presigned_query: false,
        });
    }

    let algo = find_q(query_params, "X-Amz-Algorithm");
    if algo == Some("AWS4-HMAC-SHA256") {
        let cred = find_q(query_params, "X-Amz-Credential")
            .ok_or_else(|| BrevityError::Unauthorized("missing X-Amz-Credential".to_owned()))?;
        let (access_key, date_stamp, region, service) = split_credential(cred)?;
        let amz_date = find_q(query_params, "X-Amz-Date")
            .ok_or_else(|| BrevityError::Unauthorized("missing X-Amz-Date".to_owned()))?
            .to_owned();
        let sh: Vec<String> = find_q(query_params, "X-Amz-SignedHeaders")
            .ok_or_else(|| BrevityError::Unauthorized("missing X-Amz-SignedHeaders".to_owned()))?
            .split(';')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let sig = find_q(query_params, "X-Amz-Signature")
            .ok_or_else(|| BrevityError::Unauthorized("missing X-Amz-Signature".to_owned()))?
            .to_ascii_lowercase();
        return Ok(ParsedSigV4 {
            access_key,
            date_stamp,
            region,
            service,
            amz_date,
            signed_headers: sh,
            signature: sig,
            is_presigned_query: true,
        });
    }

    Err(BrevityError::Unauthorized(
        "missing SigV4 credentials".to_owned(),
    ))
}

pub fn verify_incoming_sigv4(
    parsed: &ParsedSigV4,
    method: &str,
    raw_path: &str,
    query_params: &[(String, String)],
    headers: &HeaderMap,
    secret_key: &str,
) -> Result<(), BrevityError> {
    let canonical_uri = if raw_path.is_empty() {
        "/".to_owned()
    } else {
        let decoded = percent_encoding::percent_decode_str(raw_path).decode_utf8_lossy();
        uri_encode_path(&decoded)
    };

    let filtered_query: Vec<(String, String)> = query_params
        .iter()
        .filter(|(k, _)| !(parsed.is_presigned_query && k == "X-Amz-Signature"))
        .cloned()
        .collect();
    let canonical_query = canonical_query_string(&filtered_query);

    let mut canonical_headers = String::new();
    for name in &parsed.signed_headers {
        let values: Vec<String> = headers
            .get_all(name.as_str())
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(collapse_whitespace)
            .collect();
        canonical_headers.push_str(name);
        canonical_headers.push(':');
        canonical_headers.push_str(&values.join(","));
        canonical_headers.push('\n');
    }
    let signed_headers_str = parsed.signed_headers.join(";");
    let payload_hash = if parsed.is_presigned_query {
        "UNSIGNED-PAYLOAD"
    } else {
        headers
            .get("x-amz-content-sha256")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("UNSIGNED-PAYLOAD")
    };

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers_str}\n{payload_hash}"
    );
    let canonical_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));
    let scope = format!(
        "{}/{}/{}/aws4_request",
        parsed.date_stamp, parsed.region, parsed.service
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        parsed.amz_date, scope, canonical_hash
    );

    let signing_key = derive_signing_key(
        secret_key,
        &parsed.date_stamp,
        &parsed.region,
        &parsed.service,
    )?;
    let expected = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes())?);
    let ok: bool = expected
        .as_bytes()
        .ct_eq(parsed.signature.as_bytes())
        .into();
    if !ok {
        return Err(BrevityError::Unauthorized(
            "SigV4 signature mismatch".to_owned(),
        ));
    }
    Ok(())
}

pub fn is_aws_chunked(headers: &HeaderMap) -> bool {
    let sha = headers
        .get("x-amz-content-sha256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let enc = headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    sha.starts_with("STREAMING-") || enc.contains("aws-chunked")
}

pub fn decode_aws_chunked(input: &[u8]) -> Result<Vec<u8>, BrevityError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < input.len() {
        let Some(crlf) = find_crlf(&input[pos..]) else {
            break;
        };
        let header_line = std::str::from_utf8(&input[pos..pos + crlf])
            .map_err(|_| BrevityError::Validation("invalid aws-chunked header".to_owned()))?;
        let size_hex = header_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .map_err(|_| BrevityError::Validation("invalid aws-chunked size".to_owned()))?;
        pos += crlf + 2;
        if chunk_len == 0 {
            break;
        }
        if pos + chunk_len > input.len() {
            return Err(BrevityError::Validation(
                "truncated aws-chunked body".to_owned(),
            ));
        }
        out.extend_from_slice(&input[pos..pos + chunk_len]);
        pos += chunk_len;
        if pos + 2 <= input.len() && &input[pos..pos + 2] == b"\r\n" {
            pos += 2;
        }
    }
    Ok(out)
}

fn find_crlf(slice: &[u8]) -> Option<usize> {
    slice.windows(2).position(|w| w == b"\r\n")
}

fn split_credential(cred: &str) -> Result<(String, String, String, String), BrevityError> {
    let parts: Vec<&str> = cred.split('/').collect();
    if parts.len() != 5 || parts[4] != "aws4_request" {
        return Err(BrevityError::Unauthorized(
            "invalid SigV4 credential scope".to_owned(),
        ));
    }
    Ok((
        parts[0].to_owned(),
        parts[1].to_owned(),
        parts[2].to_owned(),
        parts[3].to_owned(),
    ))
}

fn find_q<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_ws = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn derive_signing_key(
    secret_key: &str,
    date_stamp: &str,
    region: &str,
    service: &str,
) -> Result<[u8; 32], BrevityError> {
    let k_date = hmac_sha256(
        format!("AWS4{secret_key}").as_bytes(),
        date_stamp.as_bytes(),
    )?;
    let k_region = hmac_sha256(&k_date, region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, service.as_bytes())?;
    hmac_sha256(&k_service, b"aws4_request")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], BrevityError> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|e| BrevityError::Internal(format!("sigv4 hmac init: {e}")))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().into())
}
