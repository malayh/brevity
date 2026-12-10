CREATE TABLE ui_views (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    app_slug TEXT NOT NULL,
    table_name TEXT NOT NULL,
    name TEXT NOT NULL,
    view_type TEXT NOT NULL CHECK (view_type IN ('grid', 'list', 'kanban', 'gallery', 'calendar', 'form')),
    visibility TEXT NOT NULL DEFAULT 'shared' CHECK (visibility IN ('shared', 'personal')),
    position INT NOT NULL DEFAULT 0,
    config JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ui_views_lookup_idx ON ui_views (tenant_id, app_slug, table_name, position);

CREATE TABLE ui_saved_queries (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    app_slug TEXT,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    sql TEXT NOT NULL,
    params JSONB NOT NULL DEFAULT '[]'::jsonb,
    visibility TEXT NOT NULL DEFAULT 'shared' CHECK (visibility IN ('shared', 'personal')),
    created_by UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX ui_saved_queries_lookup_idx ON ui_saved_queries (tenant_id, app_slug);
