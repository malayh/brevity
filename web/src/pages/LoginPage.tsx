import { useState, type FormEvent } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { AlertCircle, ArrowRight, LogOut, Moon, ShieldAlert, Sun } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { ApiError, getApiBaseUrl } from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useTheme } from "@/lib/theme";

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
      <div className="flex h-dvh flex-col overflow-y-auto bg-canvas px-4 py-4 brv-safe-inset">
        <ThemeSwitch theme={theme} setTheme={setTheme} />
        <div className="grid flex-1 place-items-center py-4">
          <Card className="flex w-full max-w-[400px] flex-col gap-[18px] p-5 sm:p-[26px] brv-overlay-shadow">
            <Logo />
            <div>
              <h1 className="text-base font-semibold tracking-tight">No tenant access</h1>
              <p className="mt-1 text-fg-secondary">
                Signed in as <code className="font-mono text-xs">{me.user.email}</code>.
              </p>
            </div>
            <div className="flex items-start gap-2.5 rounded-[6px] border border-[var(--brv-warn-border)] bg-[var(--brv-warn-subtle)] p-3 text-xs text-warn">
              <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
              <div>
                <b>Admin accounts have no web UI.</b> This interface serves tenant members only.
                Use the <code className="font-mono">brevity</code> CLI for cluster administration, or
                join a tenant membership to browse its apps.
              </div>
            </div>
            <Button variant="default" size="default" onClick={logout} className="w-full">
              <LogOut className="h-4 w-4" />
              Sign in as a tenant user
            </Button>
          </Card>
        </div>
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
    <div className="flex h-dvh flex-col overflow-y-auto bg-canvas px-4 py-4 brv-safe-inset">
      <ThemeSwitch theme={theme} setTheme={setTheme} />
      <div className="grid flex-1 place-items-center py-4">
        <Card className="flex w-full max-w-[400px] flex-col gap-[18px] p-5 sm:p-[26px] brv-overlay-shadow">
          <Logo />
          <div>
            <h1 className="text-base font-semibold tracking-tight">Sign in to your tenant</h1>
            <p className="mt-1 text-fg-secondary">
              Browse files, blobs, and databases across your apps.
            </p>
          </div>
          {expiredNotice && (
            <div className="flex items-start gap-2 rounded-[6px] border border-[var(--brv-warn-border)] bg-[var(--brv-warn-subtle)] px-3 py-2 text-xs text-warn">
              <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
              <span>Your session expired. Sign in again to continue.</span>
            </div>
          )}
          {error && (
            <div className="flex items-start gap-2 rounded-[6px] border border-[var(--brv-error-border)] bg-[var(--brv-error-subtle)] px-3 py-2 text-xs text-error">
              <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
              <span>{error}</span>
            </div>
          )}
          <form onSubmit={handleSubmit} className="flex flex-col gap-3">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="email">Email</Label>
              <Input
                id="email"
                type="email"
                required
                autoComplete="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                placeholder="demo@acme.dev"
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="password">Password</Label>
              <Input
                id="password"
                type="password"
                required
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
            </div>
            <Button type="submit" variant="default" size="default" disabled={submitting} className="mt-1 w-full">
              <ArrowRight className="h-4 w-4" />
              {submitting ? "Signing in..." : "Sign in"}
            </Button>
          </form>
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line-subtle pt-3 text-[11px] text-fg-muted">
            <span className="min-w-0 truncate font-mono">API: {getApiBaseUrl()}</span>
            <span className="shrink-0">Tenant users only</span>
          </div>
        </Card>
      </div>
    </div>
  );
}

function Logo() {
  return <img src="/assets/brevity-icon.svg" alt="Brevity" className="h-9 w-9" />;
}

function ThemeSwitch({
  theme,
  setTheme,
}: {
  theme: "dark" | "light";
  setTheme: (t: "dark" | "light") => void;
}) {
  return (
    <div className="flex shrink-0 justify-end">
      <Tabs value={theme} onValueChange={(v) => setTheme(v === "light" ? "light" : "dark")}>
        <TabsList>
          <TabsTrigger value="dark">
            <Moon className="h-3.5 w-3.5" />
            Dark
          </TabsTrigger>
          <TabsTrigger value="light">
            <Sun className="h-3.5 w-3.5" />
            Light
          </TabsTrigger>
        </TabsList>
      </Tabs>
    </div>
  );
}
