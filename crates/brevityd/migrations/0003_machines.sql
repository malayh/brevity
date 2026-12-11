ALTER TABLE audit_log DROP CONSTRAINT audit_log_surface_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_surface_check CHECK (
    surface IN (
        'control', 'db_rest', 'db_sql', 'pg_wire',
        'blob_http', 'blob_s3', 'fs_grpc', 'fs_http', 'pitr',
        'machine_control', 'machine_fs', 'machine_exec',
        'machine_tunnel', 'machine_screen', 'machine_clipboard'
    )
);

ALTER TABLE tokens
    ADD COLUMN machine_scopes JSONB NOT NULL DEFAULT '{"mode":"inherit_apps"}'::jsonb;

CREATE TABLE machine_join_tokens (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash BYTEA NOT NULL UNIQUE,
    app_scopes JSONB NOT NULL DEFAULT '{"mode":"all"}'::jsonb,
    forced_tags TEXT[] NOT NULL DEFAULT '{}',
    ephemeral_only BOOLEAN NOT NULL DEFAULT false,
    max_uses INT,
    uses_count INT NOT NULL DEFAULT 0,
    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE machines (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    slug TEXT NOT NULL,
    credential_prefix TEXT NOT NULL,
    credential_hash BYTEA NOT NULL UNIQUE,
    app_scopes JSONB NOT NULL DEFAULT '{"mode":"all"}'::jsonb,
    tags TEXT[] NOT NULL DEFAULT '{}',
    ephemeral BOOLEAN NOT NULL DEFAULT false,
    ephemeral_grace_secs INT NOT NULL DEFAULT 60,
    status TEXT NOT NULL DEFAULT 'offline' CHECK (status IN ('online', 'offline', 'revoked')),
    os TEXT NOT NULL DEFAULT '',
    arch TEXT NOT NULL DEFAULT '',
    hostname TEXT NOT NULL DEFAULT '',
    agent_version TEXT NOT NULL DEFAULT '',
    offered_capabilities TEXT[] NOT NULL DEFAULT '{}',
    fs_roots JSONB NOT NULL DEFAULT '[]'::jsonb,
    services JSONB NOT NULL DEFAULT '[]'::jsonb,
    system_info JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at TIMESTAMPTZ,
    disconnected_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, slug)
);

CREATE INDEX machines_tenant_status_idx ON machines (tenant_id, status);
CREATE INDEX machines_ephemeral_reap_idx ON machines (ephemeral, status, disconnected_at)
    WHERE ephemeral = true AND status = 'offline';

CREATE TABLE machine_leases (
    machine_id UUID NOT NULL REFERENCES machines(id) ON DELETE CASCADE,
    surface TEXT NOT NULL CHECK (surface IN ('all', 'screen', 'browser', 'exec', 'fs')),
    holder_token_id UUID REFERENCES tokens(id) ON DELETE CASCADE,
    holder_user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    holder_agent_id TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (machine_id, surface),
    CHECK (holder_token_id IS NOT NULL OR holder_user_id IS NOT NULL)
);
