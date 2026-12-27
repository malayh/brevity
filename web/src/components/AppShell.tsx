import { useState, type ReactNode } from "react";
import { Link, NavLink, useNavigate, useParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import {
  Archive,
  ChevronsUpDown,
  Database,
  FolderTree,
  GitBranch,
  LayoutDashboard,
  LogOut,
  Menu,
  Monitor,
  Moon,
  Sun,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { listMachinesSummaryApi } from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

export function AppShell({ children }: { children: ReactNode }) {
  const { tenant = "" } = useParams();
  const { me, logout } = useAuth();
  const { theme, setTheme } = useTheme();
  const navigate = useNavigate();
  const [drawerOpen, setDrawerOpen] = useState(false);

  const tenants = me?.tenants ?? [];
  const activeTenant = tenants.find((t) => t.slug === tenant) ?? tenants[0];

  const machinesQuery = useQuery({
    queryKey: ["machines", "summary", tenant],
    queryFn: () => listMachinesSummaryApi(tenant),
    enabled: Boolean(tenant),
    refetchInterval: 15_000,
    refetchIntervalInBackground: false,
  });
  const totalMachines = machinesQuery.data?.length ?? 0;
  const onlineMachines = (machinesQuery.data ?? []).filter((m) => m.status === "online").length;

  const initials = (me?.user.email || "U")
    .split("@")[0]
    .slice(0, 2)
    .toUpperCase();

  const tenantInitial = (activeTenant?.slug || tenant || "T").slice(0, 1).toUpperCase();

  const handleTenantChange = (nextSlug: string) => {
    setDrawerOpen(false);
    navigate(`/${nextSlug}`);
  };

  const navClass = ({ isActive }: { isActive: boolean }) =>
    cn(
      "flex h-[30px] items-center gap-2 rounded-[6px] px-2 text-[13px] font-medium transition-colors",
      isActive
        ? "bg-selected text-fg ring-1 ring-inset ring-brand-border [&_svg]:text-brand-fg"
        : "text-fg-secondary hover:bg-hover hover:text-fg [&_svg]:text-fg-muted",
    );

  const sidebarInner = (
    <div className="flex h-full flex-col bg-surface">
      <div className="flex flex-col gap-2 border-b border-line-subtle p-3">
        <div className="flex items-center justify-between gap-2">
          <Link to={tenant ? `/${tenant}` : "/"} className="inline-flex items-center gap-2">
            <img src="/assets/brevity-icon.svg" alt="Brevity" className="h-7 w-7" />
            <span className="text-sm font-semibold tracking-tight text-fg">Brevity</span>
          </Link>
        </div>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label="Select tenant"
              title={activeTenant?.slug || tenant}
              className="flex h-[32px] w-full min-w-0 cursor-pointer items-center gap-2 rounded-[6px] border border-line bg-raised px-2.5 text-left text-xs font-medium text-fg transition-colors hover:border-line-strong focus-visible:outline-2 focus-visible:outline-ring"
            >
              <span className="inline-grid h-4 w-4 shrink-0 place-items-center rounded-[4px] bg-brand-subtle text-[10px] font-bold text-brand-fg">
                {tenantInitial}
              </span>
              <span className="min-w-0 flex-1 truncate">{activeTenant?.slug || tenant}</span>
              <Badge variant="neutral" className="text-[10px]">
                {activeTenant?.role || "member"}
              </Badge>
              <ChevronsUpDown className="h-3 w-3 shrink-0 text-fg-muted" />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="w-56">
            <DropdownMenuLabel>Tenants</DropdownMenuLabel>
            {tenants.map((t) => (
              <DropdownMenuItem key={t.id} onSelect={() => handleTenantChange(t.slug)}>
                <span className="truncate font-medium">{t.slug}</span>
                {t.slug === tenant ? (
                  <Badge variant="brand">active</Badge>
                ) : (
                  <span className="text-[11px] text-fg-muted">{t.role}</span>
                )}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      <nav className="flex flex-1 flex-col gap-3.5 overflow-y-auto px-2 py-2.5" aria-label="Main">
        {tenant && (
          <div className="flex flex-col gap-0.5">
            <span className="px-2 py-1 text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
              Workspace
            </span>
            <NavLink end to={`/${tenant}`} className={navClass} onClick={() => setDrawerOpen(false)}>
              <LayoutDashboard className="h-[15px] w-[15px] shrink-0" />
              <span className="truncate">Overview</span>
            </NavLink>
            <NavLink to={`/${tenant}/files`} className={navClass} onClick={() => setDrawerOpen(false)}>
              <FolderTree className="h-[15px] w-[15px] shrink-0" />
              <span className="truncate">Files</span>
            </NavLink>
            <NavLink to={`/${tenant}/blobs`} className={navClass} onClick={() => setDrawerOpen(false)}>
              <Archive className="h-[15px] w-[15px] shrink-0" />
              <span className="truncate">Blobs</span>
            </NavLink>
            <NavLink to={`/${tenant}/code`} className={navClass} onClick={() => setDrawerOpen(false)}>
              <GitBranch className="h-[15px] w-[15px] shrink-0" />
              <span className="truncate">Code</span>
            </NavLink>
            <NavLink to={`/${tenant}/db`} className={navClass} onClick={() => setDrawerOpen(false)}>
              <Database className="h-[15px] w-[15px] shrink-0" />
              <span className="truncate">Database</span>
            </NavLink>
            <NavLink
              to={`/${tenant}/machines`}
              className={navClass}
              onClick={() => setDrawerOpen(false)}
            >
              <Monitor className="h-[15px] w-[15px] shrink-0" />
              <span className="flex-1 truncate">Machines</span>
              {totalMachines > 0 && (
                <Badge
                  variant={onlineMachines > 0 ? "ok" : "neutral"}
                  className="ml-auto font-mono text-[10px]"
                >
                  {onlineMachines}/{totalMachines}
                </Badge>
              )}
            </NavLink>
          </div>
        )}
      </nav>

      <div className="flex flex-col gap-2 border-t border-line-subtle p-2.5 pb-[max(0.625rem,env(safe-area-inset-bottom))]">
        <Tabs value={theme} onValueChange={(v) => setTheme(v === "light" ? "light" : "dark")}>
          <TabsList className="grid w-full grid-cols-2">
            <TabsTrigger value="dark" className="w-full">
              <Moon className="h-3 w-3" />
              Dark
            </TabsTrigger>
            <TabsTrigger value="light" className="w-full">
              <Sun className="h-3 w-3" />
              Light
            </TabsTrigger>
          </TabsList>
        </Tabs>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              className="flex w-full cursor-pointer items-center gap-2 rounded-[6px] p-1.5 text-left transition-colors hover:bg-hover focus-visible:outline-2 focus-visible:outline-ring"
            >
              <span className="inline-grid h-6 w-6 shrink-0 place-items-center rounded-full bg-brand-subtle text-[10px] font-semibold text-brand-fg ring-1 ring-inset ring-brand-border">
                {initials}
              </span>
              <div className="min-w-0 flex-1">
                <div className="truncate text-xs font-medium leading-[15px] text-fg">
                  {me?.user.email}
                </div>
                <div className="truncate text-[11px] leading-[14px] text-fg-muted">
                  {activeTenant?.role || "member"}
                </div>
              </div>
              <ChevronsUpDown className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" side="top" className="w-52">
            <DropdownMenuLabel>Tenant account</DropdownMenuLabel>
            <div className="truncate px-2 py-1 text-[11px] text-fg-secondary">{me?.user.email}</div>
            <DropdownMenuSeparator />
            <DropdownMenuItem onSelect={logout}>
              <span className="inline-flex items-center gap-2 text-error">
                <LogOut className="h-3.5 w-3.5" />
                Sign out
              </span>
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
  );

  return (
    <div className="flex h-dvh overflow-hidden bg-canvas text-fg">
      <aside className="hidden w-[236px] shrink-0 border-r border-line-subtle md:flex md:flex-col">
        {sidebarInner}
      </aside>

      <Sheet open={drawerOpen} onOpenChange={setDrawerOpen}>
        <SheetContent side="left" hideClose className="w-[min(280px,85vw)] p-0 md:hidden">
          <SheetTitle className="sr-only">Navigation</SheetTitle>
          {sidebarInner}
        </SheetContent>
      </Sheet>

      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex min-h-[44px] shrink-0 items-center gap-2 border-b border-line-subtle bg-surface px-3 pt-[env(safe-area-inset-top)] md:hidden">
          <Button
            variant="ghost"
            size="icon"
            onClick={() => setDrawerOpen(true)}
            aria-label="Open navigation"
          >
            <Menu className="h-4 w-4" />
          </Button>
          <img src="/assets/brevity-icon.svg" alt="" className="h-5 w-5 shrink-0" />
          <span className="min-w-0 flex-1 truncate text-xs font-semibold">{tenant}</span>
        </header>

        <main className="flex min-h-0 flex-1 flex-col overflow-hidden">{children}</main>
      </div>
    </div>
  );
}
