use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use brevity_core::error::BrevityError;

type HmacSha256 = Hmac<Sha256>;

const ENVELOPE_KEY_VERSION: u8 = 1;
const EMPTY_PAYLOAD_SHA256: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

#[derive(Clone)]
pub struct MasterKey([u8; 32]);

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey([REDACTED])")
    }
}

impl MasterKey {
    pub fn from_hex(raw: &str) -> Result<Self, BrevityError> {
        let bytes = hex::decode(raw.trim()).map_err(|_| {
            BrevityError::Validation("BREVITY_MASTER_KEY must be 64 hex chars".to_owned())
        })?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| {
            BrevityError::Validation("BREVITY_MASTER_KEY must decode to 32 bytes".to_owned())
        })?;
        Ok(Self(key))
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), BrevityError> {
        let cipher = Aes256Gcm::new_from_slice(&self.0)
            .map_err(|e| BrevityError::Internal(format!("cipher init failed: {e}")))?;
        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
            .map_err(|e| BrevityError::Internal(format!("encryption failed: {e}")))?;
        let mut versioned = Vec::with_capacity(1 + encrypted.len());
        versioned.push(ENVELOPE_KEY_VERSION);
        versioned.extend_from_slice(&encrypted);
        Ok((versioned, nonce_bytes.to_vec()))
    }

    pub fn decrypt(&self, ciphertext: &[u8], nonce: &[u8]) -> Result<Vec<u8>, BrevityError> {
        if ciphertext.is_empty() || ciphertext[0] != ENVELOPE_KEY_VERSION {
            return Err(BrevityError::Internal(
                "unsupported ciphertext key version".to_owned(),
            ));
        }
        if nonce.len() != 12 {
            return Err(BrevityError::Internal("invalid nonce length".to_owned()));
        }
        let cipher = Aes256Gcm::new_from_slice(&self.0)
            .map_err(|e| BrevityError::Internal(format!("cipher init failed: {e}")))?;
        cipher
            .decrypt(Nonce::from_slice(nonce), &ciphertext[1..])
            .map_err(|_| BrevityError::Internal("decryption failed".to_owned()))
    }

    pub fn derive_subkey(&self, domain: &[u8]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(domain);
        hasher.update(self.0);
        hasher.finalize().into()
    }

    fn jwt_key(&self) -> [u8; 32] {
        self.derive_subkey(b"brevity-jwt-v1:")
    }

    pub fn issue_jwt(
        &self,
        user_id: Uuid,
        email: &str,
        is_root_admin: bool,
    ) -> Result<String, BrevityError> {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let claims = JwtClaims {
            sub: user_id,
            email: email.to_owned(),
            is_root_admin,
            exp: (Utc::now() + Duration::hours(24)).timestamp(),
        };
        let payload_json = serde_json::to_vec(&claims)
            .map_err(|e| BrevityError::Internal(format!("jwt serialize failed: {e}")))?;
        let payload = URL_SAFE_NO_PAD.encode(payload_json);
        let signing_input = format!("{header}.{payload}");
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.jwt_key())
            .map_err(|e| BrevityError::Internal(format!("hmac init failed: {e}")))?;
        mac.update(signing_input.as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        Ok(format!("{signing_input}.{sig}"))
    }

    pub fn verify_jwt(&self, token: &str) -> Result<JwtClaims, BrevityError> {
        let mut parts = token.split('.');
        let header = parts
            .next()
            .ok_or_else(|| BrevityError::Unauthorized("invalid jwt".to_owned()))?;
        let payload = parts
            .next()
            .ok_or_else(|| BrevityError::Unauthorized("invalid jwt".to_owned()))?;
        let sig_b64 = parts
            .next()
            .ok_or_else(|| BrevityError::Unauthorized("invalid jwt".to_owned()))?;
        if parts.next().is_some() {
            return Err(BrevityError::Unauthorized("invalid jwt".to_owned()));
        }
        let sig = URL_SAFE_NO_PAD
            .decode(sig_b64)
            .map_err(|_| BrevityError::Unauthorized("invalid jwt signature".to_owned()))?;
        let signing_input = format!("{header}.{payload}");
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.jwt_key())
            .map_err(|e| BrevityError::Internal(format!("hmac init failed: {e}")))?;
        mac.update(signing_input.as_bytes());
        mac.verify_slice(&sig)
            .map_err(|_| BrevityError::Unauthorized("invalid jwt signature".to_owned()))?;
        let payload_bytes = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| BrevityError::Unauthorized("invalid jwt payload".to_owned()))?;
        let claims: JwtClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|_| BrevityError::Unauthorized("invalid jwt claims".to_owned()))?;
        if claims.exp < Utc::now().timestamp() {
            return Err(BrevityError::Unauthorized("jwt expired".to_owned()));
        }
        Ok(claims)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtClaims {
    pub sub: Uuid,
    pub email: String,
    pub is_root_admin: bool,
    pub exp: i64,
}

pub fn hash_password(password: &str) -> Result<String, BrevityError> {
    if password.len() < 8 {
        return Err(BrevityError::Validation(
            "password must be at least 8 characters".to_owned(),
        ));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| BrevityError::Internal(format!("password hash failed: {e}")))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    Sha256::digest(input).into()
}

pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub fn sigv4_head_headers(
    host: &str,
    canonical_uri: &str,
    access_key: &str,
    secret_key: &str,
    region: &str,
    now: DateTime<Utc>,
) -> Result<(String, String, String), BrevityError> {
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_headers = format!(
        "host:{host}\nx-amz-content-sha256:{EMPTY_PAYLOAD_SHA256}\nx-amz-date:{amz_date}\n"
    );
    let canonical_request = format!(
        "HEAD\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{EMPTY_PAYLOAD_SHA256}"
    );
    let canonical_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));
    let scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{canonical_hash}");

    let k_date = hmac_sha256(
        format!("AWS4{secret_key}").as_bytes(),
        date_stamp.as_bytes(),
    )?;
    let k_region = hmac_sha256(&k_date, region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, b"s3")?;
    let k_signing = hmac_sha256(&k_service, b"aws4_request")?;
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes())?);

    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    Ok((amz_date, EMPTY_PAYLOAD_SHA256.to_owned(), auth))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], BrevityError> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|e| BrevityError::Internal(format!("hmac init failed: {e}")))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_envelope_and_jwt_round_trip() {
        let key =
            MasterKey::from_hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")
                .unwrap();
        let (ct, nonce) = key.encrypt(b"super-secret").unwrap();
        assert_eq!(ct[0], ENVELOPE_KEY_VERSION);
        let pt = key.decrypt(&ct, &nonce).unwrap();
        assert_eq!(pt, b"super-secret");

        let user_id = Uuid::new_v4();
        let jwt = key.issue_jwt(user_id, "admin@example.com", true).unwrap();
        let claims = key.verify_jwt(&jwt).unwrap();
        assert_eq!(claims.sub, user_id);
        assert!(claims.is_root_admin);
    }

    #[test]
    fn argon2_password_round_trip() {
        let hash = hash_password("correcthorsebatterystaple").unwrap();
        assert!(verify_password("correcthorsebatterystaple", &hash));
        assert!(!verify_password("wrongpassword", &hash));
        assert!(hash_password("short").is_err());
    }
}
