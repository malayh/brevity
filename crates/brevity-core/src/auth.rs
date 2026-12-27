use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::BrevityError;
use crate::ids::{AppSlug, MachineSlug, MachineTag};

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
    MachineRead,
    MachineFsRead,
    MachineFsWrite,
    MachineExec,
    MachineTunnel,
    MachineScreenRead,
    MachineScreenControl,
    MachineClipboard,
    MachineLease,
    CodeRead,
    CodeWrite,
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
            Self::MachineRead => "machine:read",
            Self::MachineFsRead => "machine:fs:read",
            Self::MachineFsWrite => "machine:fs:write",
            Self::MachineExec => "machine:exec",
            Self::MachineTunnel => "machine:tunnel",
            Self::MachineScreenRead => "machine:screen:read",
            Self::MachineScreenControl => "machine:screen:control",
            Self::MachineClipboard => "machine:clipboard",
            Self::MachineLease => "machine:lease",
            Self::CodeRead => "code:read",
            Self::CodeWrite => "code:write",
        }
    }

    pub fn implies(self, needed: Capability) -> bool {
        self == needed
            || matches!(
                (self, needed),
                (Self::DbWrite, Self::DbRead)
                    | (
                        Self::MachineFsWrite,
                        Self::MachineFsRead | Self::MachineRead | Self::MachineLease
                    )
                    | (Self::MachineFsRead, Self::MachineRead)
                    | (Self::MachineExec, Self::MachineRead | Self::MachineLease)
                    | (Self::MachineTunnel, Self::MachineRead | Self::MachineLease)
                    | (
                        Self::MachineScreenControl,
                        Self::MachineScreenRead | Self::MachineRead | Self::MachineLease
                    )
                    | (Self::MachineScreenRead, Self::MachineRead)
                    | (Self::MachineClipboard, Self::MachineRead)
                    | (Self::MachineLease, Self::MachineRead)
                    | (Self::CodeWrite, Self::CodeRead)
            )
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
            "machine:read" => Ok(Self::MachineRead),
            "machine:fs:read" => Ok(Self::MachineFsRead),
            "machine:fs:write" => Ok(Self::MachineFsWrite),
            "machine:exec" => Ok(Self::MachineExec),
            "machine:tunnel" => Ok(Self::MachineTunnel),
            "machine:screen:read" => Ok(Self::MachineScreenRead),
            "machine:screen:control" => Ok(Self::MachineScreenControl),
            "machine:clipboard" => Ok(Self::MachineClipboard),
            "machine:lease" => Ok(Self::MachineLease),
            "code:read" => Ok(Self::CodeRead),
            "code:write" => Ok(Self::CodeWrite),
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

    pub fn intersects(&self, other: &AppScope) -> bool {
        match (self, other) {
            (Self::All, _) | (_, Self::All) => true,
            (Self::List { apps: a }, Self::List { apps: b }) => a.iter().any(|x| b.contains(x)),
        }
    }

    pub fn is_subset_of(&self, allowed: &AppScope) -> bool {
        match (self, allowed) {
            (_, Self::All) => true,
            (Self::All, Self::List { .. }) => false,
            (Self::List { apps: req }, Self::List { apps: max }) => {
                req.iter().all(|x| max.contains(x))
            }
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

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MachineScope {
    #[default]
    InheritApps,
    All,
    List {
        machines: Vec<MachineSlug>,
    },
    Tags {
        tags: Vec<MachineTag>,
    },
    None,
}

impl MachineScope {
    pub fn allows(
        &self,
        token_apps: &AppScope,
        machine_slug: &MachineSlug,
        machine_apps: &AppScope,
        machine_tags: &[String],
    ) -> bool {
        match self {
            Self::InheritApps => token_apps.intersects(machine_apps),
            Self::All => true,
            Self::List { machines } => machines.contains(machine_slug),
            Self::Tags { tags } => tags
                .iter()
                .all(|req| machine_tags.iter().any(|t| t == req.as_str())),
            Self::None => false,
        }
    }

    pub fn parse_spec(raw: &str) -> Result<Self, BrevityError> {
        let trimmed = raw.trim();
        match trimmed {
            "inherit" | "inherit_apps" => Ok(Self::InheritApps),
            "*" | "all" => Ok(Self::All),
            "none" => Ok(Self::None),
            _ if trimmed.starts_with("tags:") => {
                let mut tags = Vec::new();
                for part in trimmed["tags:".len()..]
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let tag = MachineTag::parse(part)?;
                    if !tags.contains(&tag) {
                        tags.push(tag);
                    }
                }
                if tags.is_empty() {
                    return Err(BrevityError::Validation(
                        "machine_scopes tags: requires at least one tag".to_owned(),
                    ));
                }
                Ok(Self::Tags { tags })
            }
            _ => {
                let mut machines = Vec::new();
                for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let slug = MachineSlug::parse(part)?;
                    if !machines.contains(&slug) {
                        machines.push(slug);
                    }
                }
                if machines.is_empty() {
                    return Err(BrevityError::Validation(
                        "machine_scopes must be inherit_apps, *, none, tags:<list>, or machine slugs".to_owned(),
                    ));
                }
                Ok(Self::List { machines })
            }
        }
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
        assert!(has_capability(&[Capability::CodeWrite], Capability::CodeRead));
        assert!(!has_capability(&[Capability::CodeRead], Capability::CodeWrite));
        assert_eq!(
            serde_json::to_string(&Capability::CodeWrite).unwrap(),
            "\"code:write\""
        );
        assert_eq!(
            "code:read".parse::<Capability>().unwrap(),
            Capability::CodeRead
        );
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

    #[test]
    fn machine_capabilities_and_scopes() {
        assert!(has_capability(
            &[Capability::MachineFsWrite],
            Capability::MachineFsRead
        ));
        assert!(has_capability(
            &[Capability::MachineFsWrite],
            Capability::MachineLease
        ));
        assert!(has_capability(
            &[Capability::MachineScreenControl],
            Capability::MachineScreenRead
        ));
        assert!(!has_capability(
            &[Capability::MachineScreenRead],
            Capability::MachineScreenControl
        ));
        assert!(has_capability(
            &[Capability::MachineExec],
            Capability::MachineRead
        ));

        let crm = AppScope::parse_spec("crm").unwrap();
        let billing = AppScope::parse_spec("billing").unwrap();
        let all = AppScope::All;
        let pc = MachineSlug::parse("malay-pc").unwrap();
        let tags = vec!["gpu".to_owned(), "linux".to_owned()];

        assert!(MachineScope::InheritApps.allows(&crm, &pc, &all, &tags));
        assert!(MachineScope::InheritApps.allows(&crm, &pc, &crm, &tags));
        assert!(!MachineScope::InheritApps.allows(&crm, &pc, &billing, &tags));
        assert!(MachineScope::All.allows(&billing, &pc, &crm, &tags));
        assert!(!MachineScope::None.allows(&all, &pc, &all, &tags));

        let tag_scope = MachineScope::parse_spec("tags:gpu,linux").unwrap();
        assert!(tag_scope.allows(&crm, &pc, &billing, &tags));
        let tag_miss = MachineScope::parse_spec("tags:gpu,macos").unwrap();
        assert!(!tag_miss.allows(&crm, &pc, &billing, &tags));

        let list_scope = MachineScope::parse_spec("malay-pc").unwrap();
        assert!(list_scope.allows(&crm, &pc, &billing, &tags));
        assert!(crm.is_subset_of(&all));
        assert!(!all.is_subset_of(&crm));
        assert!(crm.is_subset_of(&AppScope::parse_spec("crm,billing").unwrap()));
    }
}
