import { BrowserRouter, Navigate, Route, Routes, useLocation, useParams } from "react-router-dom";
import { AppShell } from "./components/AppShell";
import { useAuth } from "./lib/auth";
import { LoginPage } from "./pages/LoginPage";
import { OverviewPage } from "./pages/OverviewPage";
import { FilesPage } from "./features/files/FilesPage";
import { BlobsPage } from "./features/blobs/BlobsPage";
import { CodePage } from "./features/code/CodePage";
import { DbPage } from "./features/db/DbPage";
import { MachinesPage } from "./features/machines/MachinesPage";

function RequireTenantUser({ children }: { children: React.ReactNode }) {
  const { token, me, isLoading } = useAuth();
  const location = useLocation();

  if (!token) {
    return <Navigate to="/login" state={{ from: location.pathname + location.search }} replace />;
  }
  if (isLoading) {
    return (
      <div className="grid h-dvh place-items-center bg-canvas text-xs text-fg-muted">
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

function LegacySurfaceRedirect({ surface }: { surface: "files" | "blobs" | "db" }) {
  const { tenant = "", legacyApp = "", "*": splat = "" } = useParams();
  const clean = splat.replace(/^\/+/, "");
  if (surface === "db") {
    if (clean === "sql") return <Navigate to={`/${tenant}/db/sql`} replace />;
    if (clean === "schema") return <Navigate to={`/${tenant}/db/schema`} replace />;
    if (clean.startsWith("tables/")) {
      return <Navigate to={`/${tenant}/db/${legacyApp}/${clean}`} replace />;
    }
    return <Navigate to={`/${tenant}/db?apps=${encodeURIComponent(legacyApp)}`} replace />;
  }
  const suffix = clean ? `/${clean}` : "";
  return <Navigate to={`/${tenant}/${surface}/${legacyApp}${suffix}`} replace />;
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
              <AppShell>
                <OverviewPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/files"
          element={
            <RequireTenantUser>
              <AppShell>
                <FilesPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/files/:app/*"
          element={
            <RequireTenantUser>
              <AppShell>
                <FilesPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/blobs"
          element={
            <RequireTenantUser>
              <AppShell>
                <BlobsPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/blobs/:app"
          element={
            <RequireTenantUser>
              <AppShell>
                <BlobsPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/blobs/:app/:bucket/*"
          element={
            <RequireTenantUser>
              <AppShell>
                <BlobsPage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/code"
          element={
            <RequireTenantUser>
              <AppShell>
                <CodePage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/code/:app/:repo"
          element={
            <RequireTenantUser>
              <AppShell>
                <CodePage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/code/:app/:repo/*"
          element={
            <RequireTenantUser>
              <AppShell>
                <CodePage />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/db"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="tables" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/db/:app/tables/:table"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="tables" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/db/:app/tables/:table/views/:viewId"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="tables" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/db/sql"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="sql" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/db/schema"
          element={
            <RequireTenantUser>
              <AppShell>
                <DbPage section="schema" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/machines"
          element={
            <RequireTenantUser>
              <AppShell>
                <MachinesPage mode="fleet" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/machines/tokens"
          element={
            <RequireTenantUser>
              <AppShell>
                <MachinesPage mode="tokens" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/machines/:machine"
          element={
            <RequireTenantUser>
              <AppShell>
                <MachinesPage mode="fleet" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/machines/:machine/:tab"
          element={
            <RequireTenantUser>
              <AppShell>
                <MachinesPage mode="fleet" />
              </AppShell>
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:legacyApp/files/*"
          element={
            <RequireTenantUser>
              <LegacySurfaceRedirect surface="files" />
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:legacyApp/blobs/*"
          element={
            <RequireTenantUser>
              <LegacySurfaceRedirect surface="blobs" />
            </RequireTenantUser>
          }
        />
        <Route
          path="/:tenant/:legacyApp/db/*"
          element={
            <RequireTenantUser>
              <LegacySurfaceRedirect surface="db" />
            </RequireTenantUser>
          }
        />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </BrowserRouter>
  );
}
