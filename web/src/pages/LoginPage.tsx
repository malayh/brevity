import { useState, type FormEvent } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { AlertCircle, ArrowRight, LogOut, Moon, ShieldAlert, Sun } from "lucide-react";
import { ApiError, getApiBaseUrl } from "../lib/api";
import { useAuth } from "../lib/auth";
import { useTheme } from "../lib/theme";

export function LoginPage() {
  const { me, login, logout, expiredNotice, clearExpiredNotice } = useAuth();
  const { theme, setTheme } = useTheme();
  const navigate = useNavigate();
  const location = useLocation();
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const from = (location.state as { from?: string } | null)?.from || "/";

  if (me && me.tenants.length === 0) {
    return (
      <div className="relative grid min-h-screen place-items-center bg-canvas px-4 py-6">
        <ThemeSwitch theme={theme} setTheme={setTheme} />
        <section className="flex w-full max-w-md flex-col gap-4 rounded-xl border border-line bg-surface p-6 shadow-2xl">
          <Logo theme={theme} />
          <div>
            <h1 className="text-base font-semibold tracking-tight">No tenant access</h1>
            <p className="mt-1 text-fg-secondary">
              Signed in as <code className="font-mono text-xs">{me.user.email}</code>.
            </p>
          </div>
          <div className="flex items-start gap-2.5 rounded-md border border-[var(--brv-warn)]/40 bg-[var(--brv-warn)]/12 p-3 text-xs text-[var(--brv-warn)]">
            <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
            <div>
              <b>Admin accounts have no web UI.</b> This interface serves tenant members only.
              Use the <code className="font-mono">brevity</code> CLI for cluster administration, or
              join a tenant membership to browse its apps.
            </div>
          </div>
          <button
            type="button"
            onClick={logout}
            className="inline-flex h-9 items-center justify-center gap-2 rounded-md bg-brand px-3.5 text-sm font-medium text-fg-on-brand hover:bg-brand-hover cursor-pointer"
          >
            <LogOut className="h-4 w-4" />
            Sign in as a tenant user
          </button>
        </section>
      </div>
    );
  }

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    clearExpiredNotice();
    setSubmitting(true);
    try {
      await login(email.trim(), password);
      navigate(from, { replace: true });
    } catch (err) {
      if (err instanceof ApiError) setError(err.message);
      else setError("Unable to sign in. Check API connectivity.");
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="relative grid min-h-screen place-items-center bg-canvas px-4 py-6">
      <ThemeSwitch theme={theme} setTheme={setTheme} />
      <section className="flex w-full max-w-sm flex-col gap-4 rounded-xl border border-line bg-surface p-6 shadow-2xl">
        <Logo theme={theme} />
        <div>
          <h1 className="text-base font-semibold tracking-tight">Sign in to your tenant</h1>
          <p className="mt-1 text-fg-secondary">
            Browse files, blobs, and databases across your apps.
          </p>
        </div>
        {expiredNotice && (
          <div className="flex items-start gap-2 rounded-md border border-[var(--brv-warn)]/40 bg-[var(--brv-warn)]/12 px-3 py-2 text-xs text-[var(--brv-warn)]">
            <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
            <span>Your session expired. Sign in again to continue.</span>
          </div>
        )}
        {error && (
          <div className="flex items-start gap-2 rounded-md border border-[var(--brv-error)]/40 bg-[var(--brv-error)]/12 px-3 py-2 text-xs text-[var(--brv-error)]">
            <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
            <span>{error}</span>
          </div>
        )}
        <form onSubmit={handleSubmit} className="flex flex-col gap-3">
          <div className="flex flex-col gap-1">
            <label htmlFor="email" className="text-xs font-medium">
              Email
            </label>
            <input
              id="email"
              type="email"
              required
              autoComplete="email"
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              placeholder="priya@acme.dev"
              className="h-8 rounded-md border border-line bg-raised px-2.5 text-sm outline-none focus:border-brand-border"
            />
          </div>
          <div className="flex flex-col gap-1">
            <label htmlFor="password" className="text-xs font-medium">
              Password
            </label>
            <input
              id="password"
              type="password"
              required
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              className="h-8 rounded-md border border-line bg-raised px-2.5 text-sm outline-none focus:border-brand-border"
            />
          </div>
          <button
            type="submit"
            disabled={submitting}
            className="mt-1 inline-flex h-9 items-center justify-center gap-2 rounded-md bg-brand px-3.5 text-sm font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
          >
            <ArrowRight className="h-4 w-4" />
            {submitting ? "Signing in..." : "Sign in"}
          </button>
        </form>
        <div className="flex items-center justify-between border-t border-line-subtle pt-3 text-[11px] text-fg-muted">
          <span className="truncate font-mono">{getApiBaseUrl()}</span>
          <span>Tenant users only</span>
        </div>
      </section>
    </div>
  );
}

function Logo({ theme }: { theme: "dark" | "light" }) {
  return (
    <img
      src={theme === "light" ? "/assets/brevity-logo-on-light.svg" : "/assets/brevity-logo-on-dark.svg"}
      alt="Brevity"
      className="h-6 w-fit"
    />
  );
}

function ThemeSwitch({
  theme,
  setTheme,
}: {
  theme: "dark" | "light";
  setTheme: (t: "dark" | "light") => void;
}) {
  return (
    <div className="fixed top-4 right-4 inline-flex gap-0.5 rounded-md border border-line-subtle bg-raised p-0.5">
      <button
        type="button"
        onClick={() => setTheme("dark")}
        className={`inline-flex h-6 items-center gap-1 rounded px-2 text-xs font-medium cursor-pointer ${
          theme === "dark" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
        }`}
      >
        <Moon className="h-3.5 w-3.5" />
        Dark
      </button>
      <button
        type="button"
        onClick={() => setTheme("light")}
        className={`inline-flex h-6 items-center gap-1 rounded px-2 text-xs font-medium cursor-pointer ${
          theme === "light" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
        }`}
      >
        <Sun className="h-3.5 w-3.5" />
        Light
      </button>
    </div>
  );
}
