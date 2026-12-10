use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::BrevityError;
use crate::ids::AppSlug;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    DbRead,
    DbWrite,
    DbMigrate,
    BlobRead,
    BlobWrite,
    FsRead,
    FsWrite,
    DirectPg,
    DirectS3,
}

impl Capability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DbRead => "db:read",
            Self::DbWrite => "db:write",
            Self::DbMigrate => "db:migrate",
            Self::BlobRead => "blob:read",
            Self::BlobWrite => "blob:write",
            Self::FsRead => "fs:read",
            Self::FsWrite => "fs:write",
            Self::DirectPg => "direct:pg",
            Self::DirectS3 => "direct:s3",
        }
    }

    pub fn implies(self, needed: Capability) -> bool {
        self == needed || matches!((self, needed), (Self::DbWrite, Self::DbRead))
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Capability {
    type Err = BrevityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "db:read" => Ok(Self::DbRead),
            "db:write" => Ok(Self::DbWrite),
            "db:migrate" => Ok(Self::DbMigrate),
            "blob:read" => Ok(Self::BlobRead),
            "blob:write" => Ok(Self::BlobWrite),
            "fs:read" => Ok(Self::FsRead),
            "fs:write" => Ok(Self::FsWrite),
            "direct:pg" => Ok(Self::DirectPg),
            "direct:s3" => Ok(Self::DirectS3),
            _ => Err(BrevityError::Validation(format!(
                "unknown capability '{s}'"
            ))),
        }
    }
}

impl Serialize for Capability {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_str(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AppScope {
    All,
    List { apps: Vec<AppSlug> },
}

impl AppScope {
    pub fn allows(&self, app: &AppSlug) -> bool {
        match self {
            Self::All => true,
            Self::List { apps } => apps.contains(app),
        }
    }

    pub fn parse_spec(raw: &str) -> Result<Self, BrevityError> {
        let trimmed = raw.trim();
        if trimmed == "*" {
            return Ok(Self::All);
        }
        let mut apps = Vec::new();
        for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            apps.push(AppSlug::parse(part)?);
        }
        if apps.is_empty() {
            return Err(BrevityError::Validation(
                "app_scopes must be '*' or a non-empty list of app slugs".to_owned(),
            ));
        }
        Ok(Self::List { apps })
    }
}

pub fn has_capability(granted: &[Capability], needed: Capability) -> bool {
    granted.iter().any(|cap| cap.implies(needed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_implication_and_serde() {
        assert!(has_capability(&[Capability::DbWrite], Capability::DbRead));
        assert!(!has_capability(&[Capability::DbRead], Capability::DbWrite));
        assert!(!has_capability(
            &[Capability::DbWrite],
            Capability::DbMigrate
        ));

        let json = serde_json::to_string(&Capability::DirectS3).unwrap();
        assert_eq!(json, "\"direct:s3\"");
        let parsed: Capability = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, Capability::DirectS3);
        assert!("invalid:cap".parse::<Capability>().is_err());
    }

    #[test]
    fn app_scope_serialization_and_matching() {
        let all = AppScope::parse_spec("*").unwrap();
        assert_eq!(serde_json::to_string(&all).unwrap(), r#"{"mode":"all"}"#);
        let crm = AppSlug::parse("crm").unwrap();
        let billing = AppSlug::parse("billing").unwrap();
        assert!(all.allows(&crm));

        let list = AppScope::parse_spec("crm, billing").unwrap();
        assert_eq!(
            serde_json::to_string(&list).unwrap(),
            r#"{"mode":"list","apps":["crm","billing"]}"#
        );
        assert!(list.allows(&crm));
        assert!(list.allows(&billing));
        assert!(!list.allows(&AppSlug::parse("hr").unwrap()));
        assert!(AppScope::parse_spec("").is_err());
    }
}
