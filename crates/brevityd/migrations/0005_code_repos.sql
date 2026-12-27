ALTER TABLE audit_log DROP CONSTRAINT audit_log_surface_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_surface_check CHECK (
    surface IN (
        'control', 'db_rest', 'db_sql', 'pg_wire',
        'blob_http', 'blob_s3', 'fs_grpc', 'fs_http', 'pitr',
        'machine_control', 'machine_fs', 'machine_exec',
        'machine_tunnel', 'machine_screen', 'machine_clipboard',
        'git_http', 'code_api'
    )
);

CREATE TABLE app_repos (
    id UUID PRIMARY KEY,
    app_id UUID NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    default_branch TEXT NOT NULL DEFAULT 'main',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (app_id, name)
);
