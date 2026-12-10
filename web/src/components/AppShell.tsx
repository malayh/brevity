import { useState, type ReactNode } from "react";
import { Link, NavLink, useNavigate, useParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import {
  Archive,
  Box,
  Database,
  FolderTree,
  LayoutDashboard,
  LogOut,
  Menu,
  Moon,
  Network,
  Sun,
  Terminal,
  X,
} from "lucide-react";
import { listAppsApi } from "../lib/api";
import { useAuth } from "../lib/auth";
import { useTheme } from "../lib/theme";

export function AppShell({ children }: { children: ReactNode }) {
  const { tenant = "", app = "" } = useParams();
  const { me, logout } = useAuth();
  const { theme, setTheme } = useTheme();
  const navigate = useNavigate();
  const [drawerOpen, setDrawerOpen] = useState(false);

  const tenants = me?.tenants ?? [];
  const activeTenant = tenants.find((t) => t.slug === tenant) ?? tenants[0];

  const appsQuery = useQuery({
    queryKey: ["apps", tenant],
    queryFn: () => listAppsApi(tenant),
    enabled: Boolean(tenant),
  });
  const apps = appsQuery.data ?? [];

  const initials = (me?.user.email || "U")
    .split("@")[0]
    .slice(0, 2)
    .toUpperCase();

  const handleTenantChange = (nextSlug: string) => {
    setDrawerOpen(false);
    navigate(`/${nextSlug}`);
  };

  const handleAppChange = (nextApp: string) => {
    setDrawerOpen(false);
    navigate(`/${tenant}/${nextApp}`);
  };

  const navClass = ({ isActive }: { isActive: boolean }) =>
    `flex h-8 items-center gap-2 rounded-md px-2 text-[13px] font-medium transition-colors ${
      isActive
        ? "bg-selected text-fg ring-1 ring-inset ring-brand-border"
        : "text-fg-secondary hover:bg-hover hover:text-fg"
    }`;

  return (
    <div className="flex h-screen overflow-hidden bg-canvas text-fg">
      {drawerOpen && (
        <div
          className="fixed inset-0 z-30 bg-black/55 md:hidden"
          onClick={() => setDrawerOpen(false)}
        />
      )}

      <aside
        className={`fixed inset-y-0 left-0 z-40 flex w-60 shrink-0 flex-col border-r border-line-subtle bg-surface transition-transform md:static md:translate-x-0 ${
          drawerOpen ? "translate-x-0" : "-translate-x-full"
        }`}
      >
        <div className="flex flex-col gap-2.5 border-b border-line-subtle p-3">
          <div className="flex items-center justify-between">
            <Link to={tenant && app ? `/${tenant}/${app}` : "/"} className="inline-flex items-center">
              <img
                src={theme === "light" ? "/assets/brevity-logo-on-light.svg" : "/assets/brevity-logo-on-dark.svg"}
                alt="Brevity"
                className="h-6"
              />
            </Link>
            <button
              type="button"
              onClick={() => setDrawerOpen(false)}
              className="inline-flex h-7 w-7 items-center justify-center rounded-md text-fg-muted hover:bg-hover md:hidden"
              aria-label="Close navigation"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div className="grid grid-cols-2 gap-1.5">
            <label className="flex flex-col gap-0.5 text-[10px] font-semibold uppercase tracking-wide text-fg-muted">
              Tenant
              {tenants.length > 1 ? (
                <select
                  aria-label="Select tenant"
                  value={tenant}
                  onChange={(e) => handleTenantChange(e.target.value)}
                  className="h-7 rounded-md border border-line bg-raised px-1.5 text-xs font-medium normal-case tracking-normal text-fg outline-none focus:border-brand-border"
                >
                  {tenants.map((t) => (
                    <option key={t.id} value={t.slug}>
                      {t.slug}
                    </option>
                  ))}
                </select>
              ) : (
                <span className="flex h-7 items-center truncate rounded-md border border-line-subtle bg-raised px-2 text-xs font-medium normal-case tracking-normal text-fg">
                  {activeTenant?.slug || tenant}
                </span>
              )}
            </label>

            <label className="flex flex-col gap-0.5 text-[10px] font-semibold uppercase tracking-wide text-fg-muted">
              App
              <select
                aria-label="Select app"
                value={app}
                disabled={apps.length === 0}
                onChange={(e) => handleAppChange(e.target.value)}
                className="h-7 rounded-md border border-line bg-raised px-1.5 text-xs font-medium normal-case tracking-normal text-fg outline-none focus:border-brand-border disabled:opacity-50"
              >
                {apps.length === 0 ? (
                  <option value="">none</option>
                ) : (
                  apps.map((a) => (
                    <option key={a.id} value={a.slug}>
                      {a.slug}
                    </option>
                  ))
                )}
              </select>
            </label>
          </div>
        </div>

        <nav className="flex flex-1 flex-col gap-4 overflow-y-auto px-2 py-3" aria-label="Main">
          {tenant && app ? (
            <>
              <div className="flex flex-col gap-0.5">
                <span className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
                  Storage surfaces
                </span>
                <NavLink end to={`/${tenant}/${app}`} className={navClass} onClick={() => setDrawerOpen(false)}>
                  <LayoutDashboard className="h-4 w-4 shrink-0 text-fg-muted" />
                  <span>Overview</span>
                </NavLink>
                <NavLink to={`/${tenant}/${app}/files`} className={navClass} onClick={() => setDrawerOpen(false)}>
                  <FolderTree className="h-4 w-4 shrink-0 text-fg-muted" />
                  <span>Files</span>
                </NavLink>
                <NavLink to={`/${tenant}/${app}/blobs`} className={navClass} onClick={() => setDrawerOpen(false)}>
                  <Archive className="h-4 w-4 shrink-0 text-fg-muted" />
                  <span>Blobs</span>
                </NavLink>
                <NavLink to={`/${tenant}/${app}/db`} className={navClass} onClick={() => setDrawerOpen(false)}>
                  <Database className="h-4 w-4 shrink-0 text-fg-muted" />
                  <span>Database</span>
                </NavLink>
              </div>

              <div className="flex flex-col gap-0.5">
                <span className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
                  Database tools
                </span>
                <NavLink to={`/${tenant}/${app}/db/sql`} className={navClass} onClick={() => setDrawerOpen(false)}>
                  <Terminal className="h-4 w-4 shrink-0 text-fg-muted" />
                  <span>SQL Console</span>
                </NavLink>
                <NavLink to={`/${tenant}/${app}/db/schema`} className={navClass} onClick={() => setDrawerOpen(false)}>
                  <Network className="h-4 w-4 shrink-0 text-fg-muted" />
                  <span>Schema ERD</span>
                </NavLink>
              </div>
            </>
          ) : (
            <div className="flex flex-col items-center gap-2 px-3 py-8 text-center text-xs text-fg-muted">
              <Box className="h-5 w-5" />
              <span>No apps in this tenant yet. Apply a .brevity manifest via CLI.</span>
            </div>
          )}
        </nav>

        <div className="flex flex-col gap-2 border-t border-line-subtle p-2.5">
          <div className="grid grid-cols-2 gap-0.5 rounded-md border border-line-subtle bg-raised p-0.5">
            <button
              type="button"
              onClick={() => setTheme("dark")}
              className={`inline-flex h-6 items-center justify-center gap-1 rounded text-xs font-medium cursor-pointer ${
                theme === "dark" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
              }`}
            >
              <Moon className="h-3 w-3" />
              Dark
            </button>
            <button
              type="button"
              onClick={() => setTheme("light")}
              className={`inline-flex h-6 items-center justify-center gap-1 rounded text-xs font-medium cursor-pointer ${
                theme === "light" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
              }`}
            >
              <Sun className="h-3 w-3" />
              Light
            </button>
          </div>

          <div className="flex items-center gap-2 rounded-md px-1.5 py-1">
            <span className="inline-grid h-6 w-6 shrink-0 place-items-center rounded-full bg-brand-subtle text-[10px] font-semibold text-brand-fg ring-1 ring-inset ring-brand-border">
              {initials}
            </span>
            <div className="min-w-0 flex-1">
              <div className="truncate text-xs font-medium leading-tight">{me?.user.email}</div>
              <div className="text-[11px] leading-tight text-fg-muted">
                {activeTenant?.role || "member"}
              </div>
            </div>
            <button
              type="button"
              onClick={logout}
              title="Sign out"
              aria-label="Sign out"
              className="inline-flex h-7 w-7 items-center justify-center rounded-md text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
            >
              <LogOut className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex h-11 shrink-0 items-center gap-2 border-b border-line-subtle bg-surface px-3 md:hidden">
          <button
            type="button"
            onClick={() => setDrawerOpen(true)}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-fg-secondary hover:bg-hover"
            aria-label="Open navigation"
          >
            <Menu className="h-4 w-4" />
          </button>
          <img src="/assets/brevity-icon.svg" alt="" className="h-5 w-5" />
          <span className="truncate text-xs font-semibold">
            {tenant} {app ? `/ ${app}` : ""}
          </span>
        </header>

        <main className="flex min-h-0 flex-1 flex-col overflow-hidden">{children}</main>
      </div>
    </div>
  );
}
