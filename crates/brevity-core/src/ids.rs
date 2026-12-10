use std::fmt;
use std::str::FromStr;

use rand::Rng;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::error::BrevityError;

const BASE32_ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TenantUid(String);

impl TenantUid {
    pub fn generate() -> Self {
        let mut rng = rand::thread_rng();
        let mut out = String::with_capacity(12);
        for _ in 0..12 {
            let idx = rng.gen_range(0..32);
            out.push(BASE32_ALPHABET[idx] as char);
        }
        Self(out)
    }

    pub fn parse(raw: &str) -> Result<Self, BrevityError> {
        if raw.len() != 12 || !raw.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7')) {
            return Err(BrevityError::Validation(format!(
                "invalid tenant_uid '{raw}': must be 12 lowercase base32 chars [a-z2-7]"
            )));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn pg_db_name(&self) -> String {
        format!("t_{}", self.0)
    }

    pub fn all_ro_group_role(&self) -> String {
        format!("b_{}__all_ro", self.0)
    }

    pub fn all_rw_group_role(&self) -> String {
        format!("b_{}__all_rw", self.0)
    }

    pub fn all_ro_login_role(&self) -> String {
        format!("u_{}__all_ro", self.0)
    }

    pub fn all_rw_login_role(&self) -> String {
        format!("u_{}__all_rw", self.0)
    }

    pub fn app_group_role(&self, app: &AppSlug, level: &str) -> String {
        format!("b_{}_{}_{}", self.0, app.as_str(), level)
    }

    pub fn app_login_role(&self, app: &AppSlug, level: &str) -> String {
        format!("u_{}_{}_{}", self.0, app.as_str(), level)
    }

    pub fn s3_prefix(&self, app: &AppSlug, bucket: &BucketName) -> String {
        format!(
            "tenants/{}/apps/{}/buckets/{}",
            self.0,
            app.as_str(),
            bucket.as_str()
        )
    }
}

impl fmt::Display for TenantUid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for TenantUid {
    type Err = BrevityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for TenantUid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for TenantUid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TenantSlug(String);

impl TenantSlug {
    pub fn parse(raw: &str) -> Result<Self, BrevityError> {
        let bytes = raw.as_bytes();
        if !(3..=32).contains(&bytes.len()) {
            return Err(BrevityError::Validation(format!(
                "invalid tenant_slug '{raw}': length must be 3..=32"
            )));
        }
        if !bytes[0].is_ascii_lowercase()
            || !matches!(bytes[bytes.len() - 1], b'a'..=b'z' | b'0'..=b'9')
        {
            return Err(BrevityError::Validation(format!(
                "invalid tenant_slug '{raw}': must start with [a-z] and end with [a-z0-9]"
            )));
        }
        if !bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
            || raw.contains("--")
        {
            return Err(BrevityError::Validation(format!(
                "invalid tenant_slug '{raw}': allowed chars [a-z0-9-] with no '--'"
            )));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TenantSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for TenantSlug {
    type Err = BrevityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for TenantSlug {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for TenantSlug {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AppSlug(String);

impl AppSlug {
    pub fn parse(raw: &str) -> Result<Self, BrevityError> {
        let bytes = raw.as_bytes();
        if !(2..=30).contains(&bytes.len()) {
            return Err(BrevityError::Validation(format!(
                "invalid app_slug '{raw}': length must be 2..=30"
            )));
        }
        if !bytes[0].is_ascii_lowercase()
            || !matches!(bytes[bytes.len() - 1], b'a'..=b'z' | b'0'..=b'9')
        {
            return Err(BrevityError::Validation(format!(
                "invalid app_slug '{raw}': must start with [a-z] and end with [a-z0-9]"
            )));
        }
        if !bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
            || raw.contains("__")
        {
            return Err(BrevityError::Validation(format!(
                "invalid app_slug '{raw}': allowed chars [a-z0-9_] with no '__'"
            )));
        }
        if matches!(raw, "public" | "information_schema")
            || raw.starts_with("pg_")
            || raw.starts_with("_brevity")
        {
            return Err(BrevityError::Validation(format!(
                "invalid app_slug '{raw}': reserved schema name"
            )));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn s3_virtual_bucket(&self, bucket: &BucketName) -> String {
        format!("{}--{}", self.0.replace('_', "-"), bucket.as_str())
    }
}

impl fmt::Display for AppSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for AppSlug {
    type Err = BrevityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for AppSlug {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for AppSlug {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BucketName(String);

impl BucketName {
    pub fn parse(raw: &str) -> Result<Self, BrevityError> {
        let bytes = raw.as_bytes();
        if !(3..=30).contains(&bytes.len()) {
            return Err(BrevityError::Validation(format!(
                "invalid bucket_name '{raw}': length must be 3..=30"
            )));
        }
        if !bytes[0].is_ascii_lowercase()
            || !matches!(bytes[bytes.len() - 1], b'a'..=b'z' | b'0'..=b'9')
        {
            return Err(BrevityError::Validation(format!(
                "invalid bucket_name '{raw}': must start with [a-z] and end with [a-z0-9]"
            )));
        }
        if !bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
            || raw.contains("--")
        {
            return Err(BrevityError::Validation(format!(
                "invalid bucket_name '{raw}': allowed chars [a-z0-9-] with no '--'"
            )));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BucketName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for BucketName {
    type Err = BrevityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for BucketName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for BucketName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TokenId(pub Uuid);

impl fmt::Display for TokenId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for TokenId {
    type Err = BrevityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s)
            .map(Self)
            .map_err(|_| BrevityError::Validation(format!("invalid token_id '{s}'")))
    }
}

pub fn parse_s3_virtual_bucket(raw: &str) -> Result<(AppSlug, BucketName), BrevityError> {
    let (app_part, bucket_part) = raw
        .split_once("--")
        .ok_or_else(|| BrevityError::Validation(format!("invalid s3 bucket '{raw}'")))?;
    let app = AppSlug::parse(&app_part.replace('-', "_"))?;
    let bucket = BucketName::parse(bucket_part)?;
    Ok((app, bucket))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PG_IDENT_MAX: usize = 63;

    #[test]
    fn tenant_uid_and_pg_ident_limits() {
        let uid = TenantUid::generate();
        assert_eq!(uid.as_str().len(), 12);
        assert!(TenantUid::parse(uid.as_str()).is_ok());
        assert!(TenantUid::parse("abc123456789").is_err());
        assert!(TenantUid::parse("ABCDEFGHIJKL").is_err());
        assert!(TenantUid::parse("short").is_err());

        let max_app = AppSlug::parse("a23456789012345678901234567890").unwrap();
        assert_eq!(max_app.as_str().len(), 30);
        assert!(uid.pg_db_name().len() <= PG_IDENT_MAX);
        assert!(uid.all_ro_group_role().len() <= PG_IDENT_MAX);
        assert!(uid.all_rw_login_role().len() <= PG_IDENT_MAX);
        assert!(uid.app_group_role(&max_app, "mig").len() <= PG_IDENT_MAX);
        assert!(uid.app_login_role(&max_app, "mig").len() <= PG_IDENT_MAX);
    }

    #[test]
    fn slug_and_reserved_schema_validation() {
        assert!(TenantSlug::parse("acme").is_ok());
        assert!(TenantSlug::parse("acme-corp-1").is_ok());
        assert!(TenantSlug::parse("ab").is_err());
        assert!(TenantSlug::parse("acme--corp").is_err());
        assert!(TenantSlug::parse("acme-").is_err());
        assert!(TenantSlug::parse("1acme").is_err());

        assert!(AppSlug::parse("crm").is_ok());
        assert!(AppSlug::parse("a1").is_ok());
        assert!(AppSlug::parse("my_crm_2").is_ok());
        assert!(AppSlug::parse("a").is_err());
        assert!(AppSlug::parse("crm_").is_err());
        assert!(AppSlug::parse("crm__app").is_err());
        assert!(AppSlug::parse("public").is_err());
        assert!(AppSlug::parse("information_schema").is_err());
        assert!(AppSlug::parse("pg_catalog").is_err());
        assert!(AppSlug::parse("_brevity_internal").is_err());

        assert!(BucketName::parse("attachments").is_ok());
        assert!(BucketName::parse("ab").is_err());
        assert!(BucketName::parse("my--bucket").is_err());
        assert!(BucketName::parse("bad_bucket").is_err());
        assert!(BucketName::parse("bucket-").is_err());
    }

    #[test]
    fn s3_virtual_bucket_bijection() {
        let app = AppSlug::parse("sales_crm_1").unwrap();
        let bucket = BucketName::parse("user-uploads-01").unwrap();
        let virtual_name = app.s3_virtual_bucket(&bucket);
        assert_eq!(virtual_name, "sales-crm-1--user-uploads-01");
        let (parsed_app, parsed_bucket) = parse_s3_virtual_bucket(&virtual_name).unwrap();
        assert_eq!(parsed_app, app);
        assert_eq!(parsed_bucket, bucket);

        let max_app = AppSlug::parse("a23456789012345678901234567890").unwrap();
        let max_bucket = BucketName::parse("b23456789012345678901234567890").unwrap();
        assert_eq!(max_app.s3_virtual_bucket(&max_bucket).len(), 62);
    }
}
