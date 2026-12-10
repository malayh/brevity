import { BrowserRouter, Navigate, Route, Routes, useLocation, useParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { AppShell } from "./components/AppShell";
import { listAppsApi } from "./lib/api";
import { useAuth } from "./lib/auth";
import { LoginPage } from "./pages/LoginPage";
import { OverviewPage } from "./pages/OverviewPage";
import { FilesPage } from "./features/files/FilesPage";
import { BlobsPage } from "./features/blobs/BlobsPage";
import { DbPage } from "./features/db/DbPage";

function RequireTenantUser({ children }: { children: React.ReactNode }) {
  const { token, me, isLoading } = useAuth();
  const location = useLocation();

  if (!token) {
    return <Navigate to="/login" state={{ from: location.pathname + location.search }} replace />;
  }
  if (isLoading) {
    return (
      <div className="grid h-screen place-items-center bg-canvas text-xs text-fg-muted">
        Loading workspace...
      </div>
    );
  }
  if (!me || me.tenants.length === 0) {
    return <LoginPage />;
  }
  return <>{children}</>;
}

function RootRedirect() {
  const { me } = useAuth();
  const first = me?.tenants[0];
  if (!first) return <Navigate to="/login" replace />;
  return <Navigate to={`/${first.slug}`} replace />;
}

function TenantRedirect() {
  const { tenant = "" } = useParams();
  const appsQuery = useQuery({
    queryKey: ["apps", tenant],
    queryFn: () => listAppsApi(tenant),
    enabled: Boolean(tenant),
  });

  if (appsQuery.isLoading) {
    return (
      <AppShell>
        <div className="grid flex-1 place-items-center text-xs text-fg-muted">
          Loading apps for {tenant}...
        </div>
      </AppShell>
    );
  }

  const firstApp = appsQuery.data?.[0];
  if (firstApp) {
    return <Navigate to={`/${tenant}/${firstApp.slug}`} replace />;
  }

  return (
    <AppShell>
      <div className="grid flex-1 place-items-center p-6 text-center">
        <div className="max-w-sm rounded-lg border border-line-subtle bg-surface p-6">
          <h1 className="text-sm font-semibold">No apps in tenant &ldquo;{tenant}&rdquo;</h1>
          <p className="mt-2 text-xs text-fg-secondary">
            Apply a <code className="font-mono">.brevity</code> manifest using the CLI to create
            your first app scope.
          </p>
        </div>
      </div>
    </AppShell>
  );
}

export function App() {
  return (
    <BrowserRouter>
      <Routes>
        <Route path="/login" element={<LoginPage />} />
        <Route
          path="/"
          element={
            <RequireTenantUser>
              <RootRedirect />
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant"
          element={
            <RequireTenantUser>
              <TenantRedirect />
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app"
          element={
            <RequireTenantUser>
              <AppShell>
                <OverviewPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/files/*"
          element={
            <RequireTenantUser>
              <AppShell>
                <FilesPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/blobs"
          element={
            <RequireTenantUser>
              <AppShell>
                <BlobsPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/blobs/:bucket/*"
          element={
            <RequireTenantUser>
              <AppShell>
                <BlobsPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/db"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="tables" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/db/tables/:table"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="tables" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/db/tables/:table/views/:viewId"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="tables" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/db/sql"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="sql" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:app/db/schema"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="schema" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </BrowserRouter>
  );
}
