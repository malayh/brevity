use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::BrevityError;
use crate::ids::{validate_branch_name, AppSlug, BucketName, RepoName};

const MAX_DIR_DEPTH: usize = 16;

fn default_true() -> bool {
    true
}

fn default_branch_main() -> String {
    "main".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSpec {
    pub name: AppSlug,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BucketSpec {
    pub name: BucketName,
    #[serde(default)]
    pub public_read: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirSpec {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoSpec {
    pub name: RepoName,
    #[serde(default = "default_branch_main")]
    pub default_branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationSpec {
    pub id: String,
    #[serde(default)]
    pub up: Option<String>,
    #[serde(default)]
    pub sql_file: Option<String>,
    #[serde(default)]
    pub down: Option<String>,
    #[serde(default = "default_true")]
    pub transactional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub app: AppSpec,
    #[serde(default)]
    pub buckets: Vec<BucketSpec>,
    #[serde(default)]
    pub dirs: Vec<DirSpec>,
    #[serde(default)]
    pub repos: Vec<RepoSpec>,
    #[serde(default)]
    pub migrations: Vec<MigrationSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedMigration {
    pub id: String,
    pub up: String,
    #[serde(default)]
    pub down: Option<String>,
    #[serde(default = "default_true")]
    pub transactional: bool,
}

impl ResolvedMigration {
    pub fn checksum(&self) -> String {
        hex::encode(Sha256::digest(self.up.trim().as_bytes()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedManifest {
    pub version: u32,
    pub app: AppSpec,
    #[serde(default)]
    pub buckets: Vec<BucketSpec>,
    #[serde(default)]
    pub dirs: Vec<DirSpec>,
    #[serde(default)]
    pub repos: Vec<RepoSpec>,
    #[serde(default)]
    pub migrations: Vec<ResolvedMigration>,
}

impl Manifest {
    pub fn parse_str(raw: &str) -> Result<Self, BrevityError> {
        toml::from_str(raw)
            .map_err(|e| BrevityError::Validation(format!("invalid .brevity manifest: {e}")))
    }

    pub fn from_file(path: &Path) -> Result<ResolvedManifest, BrevityError> {
        let raw = fs::read_to_string(path).map_err(|e| {
            BrevityError::Validation(format!("failed to read manifest {}: {e}", path.display()))
        })?;
        let manifest = Self::parse_str(&raw)?;
        let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
        manifest.resolve_with_base_dir(Some(base_dir))
    }

    pub fn into_resolved(self) -> Result<ResolvedManifest, BrevityError> {
        self.resolve_with_base_dir(None)
    }

    fn resolve_with_base_dir(
        self,
        base_dir: Option<&Path>,
    ) -> Result<ResolvedManifest, BrevityError> {
        let mut resolved_migrations = Vec::with_capacity(self.migrations.len());
        for mig in self.migrations {
            validate_migration_id(&mig.id)?;
            let up_sql = match (mig.up, mig.sql_file) {
                (Some(sql), None) => sql,
                (None, Some(rel_file)) => {
                    let Some(dir) = base_dir else {
                        return Err(BrevityError::Validation(format!(
                            "migration '{}' uses sql_file '{}' without a base directory",
                            mig.id, rel_file
                        )));
                    };
                    validate_sql_file_path(&rel_file)?;
                    let full_path = dir.join(&rel_file);
                    fs::read_to_string(&full_path).map_err(|e| {
                        BrevityError::Validation(format!(
                            "migration '{}' failed to read sql_file '{}': {e}",
                            mig.id,
                            full_path.display()
                        ))
                    })?
                }
                (Some(_), Some(_)) => {
                    return Err(BrevityError::Validation(format!(
                        "migration '{}' must specify only one of 'up' or 'sql_file'",
                        mig.id
                    )));
                }
                (None, None) => {
                    return Err(BrevityError::Validation(format!(
                        "migration '{}' must specify either 'up' or 'sql_file'",
                        mig.id
                    )));
                }
            };
            resolved_migrations.push(ResolvedMigration {
                id: mig.id,
                up: up_sql,
                down: mig.down,
                transactional: mig.transactional,
            });
        }

        let resolved = ResolvedManifest {
            version: self.version,
            app: self.app,
            buckets: self.buckets,
            dirs: self.dirs,
            repos: self.repos,
            migrations: resolved_migrations,
        };
        resolved.validate()?;
        Ok(resolved)
    }
}

impl ResolvedManifest {
    pub fn validate(&self) -> Result<(), BrevityError> {
        if self.version != 1 {
            return Err(BrevityError::Validation(format!(
                "unsupported manifest version {}: expected 1",
                self.version
            )));
        }

        let mut seen_buckets = HashSet::new();
        for bucket in &self.buckets {
            if !seen_buckets.insert(bucket.name.as_str()) {
                return Err(BrevityError::Validation(format!(
                    "duplicate bucket '{}' in manifest",
                    bucket.name
                )));
            }
        }

        let mut seen_dirs = HashSet::new();
        for dir in &self.dirs {
            validate_dir_path(&dir.path)?;
            if !seen_dirs.insert(dir.path.as_str()) {
                return Err(BrevityError::Validation(format!(
                    "duplicate dir '{}' in manifest",
                    dir.path
                )));
            }
        }

        let mut seen_repos = HashSet::new();
        for repo in &self.repos {
            validate_branch_name(&repo.default_branch)?;
            if !seen_repos.insert(repo.name.as_str()) {
                return Err(BrevityError::Validation(format!(
                    "duplicate repo '{}' in manifest",
                    repo.name
                )));
            }
        }

        let mut seen_migs = HashSet::new();
        for mig in &self.migrations {
            validate_migration_id(&mig.id)?;
            if !seen_migs.insert(mig.id.as_str()) {
                return Err(BrevityError::Validation(format!(
                    "duplicate migration id '{}' in manifest",
                    mig.id
                )));
            }
            if mig.up.trim().is_empty() {
                return Err(BrevityError::Validation(format!(
                    "migration '{}' has empty SQL",
                    mig.id
                )));
            }
        }

        Ok(())
    }
}

pub fn validate_migration_id(raw: &str) -> Result<(), BrevityError> {
    let bytes = raw.as_bytes();
    if !(2..=64).contains(&bytes.len()) {
        return Err(BrevityError::Validation(format!(
            "invalid migration id '{raw}': length must be 2..=64"
        )));
    }
    if !matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9') {
        return Err(BrevityError::Validation(format!(
            "invalid migration id '{raw}': must start with [a-z0-9]"
        )));
    }
    if !bytes
        .iter()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
    {
        return Err(BrevityError::Validation(format!(
            "invalid migration id '{raw}': allowed chars [a-z0-9_-]"
        )));
    }
    Ok(())
}

pub fn validate_dir_path(raw: &str) -> Result<(), BrevityError> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.ends_with('/')
        || raw.contains('\0')
        || raw.contains('\\')
    {
        return Err(BrevityError::Validation(format!(
            "invalid dir path '{raw}': must be relative and normalized"
        )));
    }
    let mut depth = 0usize;
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(BrevityError::Validation(format!(
                "invalid dir path '{raw}': invalid segment '{seg}'"
            )));
        }
        depth += 1;
        if depth > MAX_DIR_DEPTH {
            return Err(BrevityError::Validation(format!(
                "invalid dir path '{raw}': exceeds max depth {MAX_DIR_DEPTH}"
            )));
        }
    }
    Ok(())
}

fn validate_sql_file_path(raw: &str) -> Result<(), BrevityError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(BrevityError::Validation(format!(
            "invalid sql_file path '{raw}'"
        )));
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(BrevityError::Validation(format!(
            "sql_file '{raw}' must be relative to the manifest directory"
        )));
    }
    for comp in path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(BrevityError::Validation(format!(
                "sql_file '{raw}' cannot traverse parent directories"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_manifest_and_computes_checksum() {
        let toml_src = r#"
version = 1

[app]
name = "crm"
description = "CRM records"

[[buckets]]
name = "attachments"
public_read = false

[[buckets]]
name = "exports"

[[dirs]]
path = "imports"

[[dirs]]
path = "reports/monthly"

[[repos]]
name = "app_scripts"

[[repos]]
name = "web-ui"
default_branch = "trunk"

[[migrations]]
id = "0001_init"
up = "  CREATE TABLE contacts (id UUID PRIMARY KEY);  "
down = "DROP TABLE contacts;"

[[migrations]]
id = "0002_index"
transactional = false
up = "CREATE INDEX CONCURRENTLY idx_contacts_id ON contacts (id);"
"#;
        let resolved = Manifest::parse_str(toml_src)
            .unwrap()
            .into_resolved()
            .unwrap();
        assert_eq!(resolved.app.name.as_str(), "crm");
        assert_eq!(resolved.buckets.len(), 2);
        assert_eq!(resolved.dirs.len(), 2);
        assert_eq!(resolved.repos.len(), 2);
        assert_eq!(resolved.repos[0].name.as_str(), "app_scripts");
        assert_eq!(resolved.repos[0].default_branch, "main");
        assert_eq!(resolved.repos[1].default_branch, "trunk");
        assert_eq!(resolved.migrations.len(), 2);
        assert!(resolved.migrations[0].transactional);
        assert!(!resolved.migrations[1].transactional);

        let trimmed_only = ResolvedMigration {
            id: "0001_init".to_owned(),
            up: "CREATE TABLE contacts (id UUID PRIMARY KEY);".to_owned(),
            down: None,
            transactional: true,
        };
        assert_eq!(resolved.migrations[0].checksum(), trimmed_only.checksum());
    }

    #[test]
    fn rejects_unknown_fields_and_invalid_rules() {
        let unknown_key = r#"
version = 1
extra = "nope"
[app]
name = "crm"
"#;
        assert!(Manifest::parse_str(unknown_key).is_err());

        let both_up_and_file = r#"
version = 1
[app]
name = "crm"
[[migrations]]
id = "0001_init"
up = "SELECT 1;"
sql_file = "0001.sql"
"#;
        assert!(Manifest::parse_str(both_up_and_file)
            .unwrap()
            .into_resolved()
            .is_err());

        let bad_dir = r#"
version = 1
[app]
name = "crm"
[[dirs]]
path = "../escape"
"#;
        assert!(Manifest::parse_str(bad_dir)
            .unwrap()
            .into_resolved()
            .is_err());

        let dup_bucket = r#"
version = 1
[app]
name = "crm"
[[buckets]]
name = "files"
[[buckets]]
name = "files"
"#;
        assert!(Manifest::parse_str(dup_bucket)
            .unwrap()
            .into_resolved()
            .is_err());

        let dup_repo = r#"
version = 1
[app]
name = "crm"
[[repos]]
name = "code"
[[repos]]
name = "code"
"#;
        assert!(Manifest::parse_str(dup_repo)
            .unwrap()
            .into_resolved()
            .is_err());

        let bad_branch = r#"
version = 1
[app]
name = "crm"
[[repos]]
name = "code"
default_branch = "../bad"
"#;
        assert!(Manifest::parse_str(bad_branch)
            .unwrap()
            .into_resolved()
            .is_err());

        let bad_version = r#"
version = 2
[app]
name = "crm"
"#;
        assert!(Manifest::parse_str(bad_version)
            .unwrap()
            .into_resolved()
            .is_err());
    }

    #[test]
    fn loads_relative_sql_file_from_disk() {
        let dir =
            std::env::temp_dir().join(format!("brevity_manifest_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("migrations")).unwrap();
        fs::write(
            dir.join("migrations/0001_deals.sql"),
            "CREATE TABLE deals (id UUID PRIMARY KEY);",
        )
        .unwrap();
        let manifest_path = dir.join("crm.brevity");
        fs::write(
            &manifest_path,
            r#"
version = 1
[app]
name = "crm"
[[migrations]]
id = "0001_deals"
sql_file = "migrations/0001_deals.sql"
"#,
        )
        .unwrap();

        let resolved = Manifest::from_file(&manifest_path).unwrap();
        assert_eq!(
            resolved.migrations[0].up,
            "CREATE TABLE deals (id UUID PRIMARY KEY);"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
