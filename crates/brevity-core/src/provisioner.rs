use std::future::Future;
use std::pin::Pin;

use crate::error::BrevityError;
use crate::ids::{AppSlug, TenantUid};
use crate::manifest::{BucketSpec, DirSpec, RepoSpec};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait ResourceProvisioner: Send + Sync {
    fn provision_buckets<'a>(
        &'a self,
        tenant_uid: &'a TenantUid,
        app: &'a AppSlug,
        buckets: &'a [BucketSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>>;

    fn provision_dirs<'a>(
        &'a self,
        tenant_uid: &'a TenantUid,
        app: &'a AppSlug,
        dirs: &'a [DirSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>>;

    fn provision_repos<'a>(
        &'a self,
        tenant_uid: &'a TenantUid,
        app: &'a AppSlug,
        repos: &'a [RepoSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>>;
}

#[derive(Debug, Default)]
pub struct NoopResourceProvisioner;

impl ResourceProvisioner for NoopResourceProvisioner {
    fn provision_buckets<'a>(
        &'a self,
        _tenant_uid: &'a TenantUid,
        _app: &'a AppSlug,
        _buckets: &'a [BucketSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>> {
        Box::pin(async { Ok(()) })
    }

    fn provision_dirs<'a>(
        &'a self,
        _tenant_uid: &'a TenantUid,
        _app: &'a AppSlug,
        _dirs: &'a [DirSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>> {
        Box::pin(async { Ok(()) })
    }

    fn provision_repos<'a>(
        &'a self,
        _tenant_uid: &'a TenantUid,
        _app: &'a AppSlug,
        _repos: &'a [RepoSpec],
    ) -> BoxFuture<'a, Result<(), BrevityError>> {
        Box::pin(async { Ok(()) })
    }
}
