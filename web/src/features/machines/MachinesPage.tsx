import { useMemo, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Activity,
  ArrowLeft,
  FolderTree,
  KeyRound,
  Monitor,
  Network,
  PanelLeft,
  Plus,
  RefreshCw,
  Search,
  Server,
  Terminal,
} from "lucide-react";
import { AppFilterDropdown, useAppFilter } from "@/components/AppFilterDropdown";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { getTenantCatalogApi } from "@/lib/api";
import { useToast } from "@/lib/toast";
import { useIsDesktop } from "@/lib/useMediaQuery";
import { cn } from "@/lib/utils";
import {
  formatAppScope,
  getMachineApi,
  listMachinesApi,
  machineMatchesApps,
  pingMachineApi,
} from "./api";
import { JoinTokensPanel, MintJoinTokenModal } from "./JoinTokensPanel";
import { MachineFilesTab } from "./MachineFilesTab";
import { OverviewTab } from "./OverviewTab";
import { ScreenTab } from "./ScreenTab";
import { ServicesTab } from "./ServicesTab";
import { TerminalTab } from "./TerminalTab";

type MachineTabId = "overview" | "terminal" | "files" | "screen" | "services";

export function MachinesPage({ mode = "fleet" }: { mode?: "fleet" | "tokens" }) {
  const { tenant = "", machine: routeMachine = "", tab: routeTab = "overview" } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const isDesktop = useIsDesktop();

  const [statusFilter, setStatusFilter] = useState<"all" | "online" | "offline">("all");
  const [tagFilter, setTagFilter] = useState<string>("__all__");
  const [search, setSearch] = useState("");
  const [mintOpen, setMintOpen] = useState(false);
  const [fleetDrawerOpen, setFleetDrawerOpen] = useState(false);
  const [pingResult, setPingResult] = useState<{ slug: string; text: string; ok: boolean } | null>(
    null,
  );
  const [pinging, setPinging] = useState(false);

  const catalogQuery = useQuery({
    queryKey: ["tenant", "catalog", tenant],
    queryFn: () => getTenantCatalogApi(tenant),
    enabled: Boolean(tenant),
    staleTime: 30_000,
  });

  const allAppSummaries = useMemo(
    () => (catalogQuery.data?.apps ?? []).map((a) => a.app),
    [catalogQuery.data],
  );
  const allAppSlugs = useMemo(() => allAppSummaries.map((a) => a.slug), [allAppSummaries]);
  const { selected: selectedApps, setSelected: setSelectedApps, querySuffix } =
    useAppFilter(allAppSlugs);

  const machinesQuery = useQuery({
    queryKey: ["machines", "list", tenant],
    queryFn: () => listMachinesApi(tenant),
    enabled: Boolean(tenant),
    refetchInterval: 15_000,
    refetchIntervalInBackground: false,
  });

  const allMachines = machinesQuery.data ?? [];
  const allTags = useMemo(() => {
    const set = new Set<string>();
    for (const m of allMachines) {
      for (const t of m.tags) set.add(t);
    }
    return [...set].sort();
  }, [allMachines]);

  const filteredMachines = useMemo(() => {
    const q = search.trim().toLowerCase();
    return allMachines.filter((m) => {
      if (statusFilter !== "all" && m.status !== statusFilter) return false;
      if (!machineMatchesApps(m.app_scopes, selectedApps)) return false;
      if (tagFilter !== "__all__" && !m.tags.includes(tagFilter)) return false;
      if (
        q &&
        !m.slug.toLowerCase().includes(q) &&
        !m.hostname.toLowerCase().includes(q) &&
        !m.tags.some((t) => t.toLowerCase().includes(q)) &&
        !m.services.some((s) => s.name.toLowerCase().includes(q))
      ) {
        return false;
      }
      return true;
    });
  }, [allMachines, statusFilter, selectedApps, tagFilter, search]);

  const activeSlug =
    mode === "tokens"
      ? ""
      : routeMachine && allMachines.some((m) => m.slug === routeMachine)
        ? routeMachine
        : isDesktop
          ? filteredMachines[0]?.slug ?? ""
          : "";

  const activeTab: MachineTabId =
    routeTab === "terminal" ||
    routeTab === "files" ||
    routeTab === "screen" ||
    routeTab === "services"
      ? routeTab
      : "overview";

  const detailQuery = useQuery({
    queryKey: ["machines", "detail", tenant, activeSlug],
    queryFn: () => getMachineApi(tenant, activeSlug),
    enabled: Boolean(tenant && activeSlug && mode === "fleet"),
    refetchInterval: 15_000,
    refetchIntervalInBackground: false,
  });

  const detail = detailQuery.data;
  const onlineCount = allMachines.filter((m) => m.status === "online").length;

  const refreshAll = async () => {
    await queryClient.invalidateQueries({ queryKey: ["machines", "list", tenant] });
    if (activeSlug) {
      await queryClient.invalidateQueries({ queryKey: ["machines", "detail", tenant, activeSlug] });
    }
  };

  const handlePing = async () => {
    if (!activeSlug || pinging) return;
    setPinging(true);
    try {
      const res = await pingMachineApi(tenant, activeSlug);
      setPingResult({ slug: activeSlug, text: `${res.latency_ms}ms`, ok: true });
      toast.push(`${activeSlug} responded in ${res.latency_ms}ms`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : "offline";
      setPingResult({ slug: activeSlug, text: "offline", ok: false });
      toast.push(msg, "error");
    } finally {
      setPinging(false);
    }
  };

  const selectMachine = (slug: string, tab: MachineTabId = activeTab) => {
    setFleetDrawerOpen(false);
    navigate(`/${tenant}/machines/${encodeURIComponent(slug)}/${tab}${querySuffix}`);
  };

  const tabs: Array<{
    id: MachineTabId;
    label: string;
    shortLabel: string;
    icon: React.ReactNode;
  }> = [
    {
      id: "overview",
      label: "Overview & Leases",
      shortLabel: "Overview",
      icon: <Server className="h-3.5 w-3.5" />,
    },
    {
      id: "terminal",
      label: "Terminal",
      shortLabel: "Terminal",
      icon: <Terminal className="h-3.5 w-3.5" />,
    },
    {
      id: "files",
      label: "Remote Files",
      shortLabel: "Files",
      icon: <FolderTree className="h-3.5 w-3.5" />,
    },
    {
      id: "screen",
      label: "Screen & Clipboard",
      shortLabel: "Screen",
      icon: <Monitor className="h-3.5 w-3.5" />,
    },
    {
      id: "services",
      label: "Services & Browser",
      shortLabel: "Services",
      icon: <Network className="h-3.5 w-3.5" />,
    },
  ];

  const showMobileFleetList = !isDesktop && mode === "fleet" && !activeSlug && allMachines.length > 0;
  const hideMobilePageHeader = !isDesktop && mode === "fleet" && Boolean(activeSlug);

  const fleetListInner = (
    <div className="flex h-full min-h-0 flex-col bg-surface">
      <div className="flex flex-col gap-2 border-b border-line-subtle p-2.5">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
          <Input
            uiSize="sm"
            type="search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Filter slug, tag, service..."
            className="pl-8"
          />
        </div>
        <div className="flex items-center gap-1.5">
          {(["all", "online", "offline"] as const).map((st) => (
            <button
              key={st}
              type="button"
              onClick={() => setStatusFilter(st)}
              className={cn(
                "flex-1 cursor-pointer rounded-[6px] border px-2 py-1 text-[11px] font-medium capitalize transition-colors",
                statusFilter === st
                  ? "border-brand-border bg-selected text-fg"
                  : "border-line bg-raised text-fg-secondary hover:text-fg",
              )}
            >
              {st}
            </button>
          ))}
        </div>
        {allTags.length > 0 && (
          <Select value={tagFilter} onValueChange={setTagFilter}>
            <SelectTrigger uiSize="sm" aria-label="Filter by tag" className="w-full font-mono">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="__all__">All tags</SelectItem>
              {allTags.map((t) => (
                <SelectItem key={t} value={t} className="font-mono">
                  tag: {t}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        )}
      </div>

      <div className="flex-1 overflow-y-auto p-2">
        {machinesQuery.isLoading ? (
          <div className="p-4 text-center text-xs text-fg-muted">Loading fleet...</div>
        ) : filteredMachines.length === 0 ? (
          <div className="p-4 text-center text-xs text-fg-muted">No matching machines.</div>
        ) : (
          <div className="flex flex-col gap-1">
            {filteredMachines.map((m) => {
              const isAct = mode === "fleet" && m.slug === activeSlug;
              return (
                <button
                  key={m.id}
                  type="button"
                  onClick={() => selectMachine(m.slug)}
                  className={cn(
                    "flex w-full cursor-pointer flex-col gap-1 rounded-[6px] p-2.5 text-left text-xs transition-colors",
                    isAct
                      ? "bg-selected text-fg ring-1 ring-inset ring-brand-border"
                      : "text-fg-secondary hover:bg-hover hover:text-fg",
                  )}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="flex min-w-0 items-center gap-1.5 font-mono font-semibold text-fg">
                      <span
                        className={cn(
                          "h-2 w-2 shrink-0 rounded-full",
                          m.status === "online" ? "bg-ok" : "bg-fg-muted/50",
                        )}
                      />
                      <span className="truncate">{m.slug}</span>
                    </span>
                    <span className="shrink-0 font-mono text-[10px] text-fg-muted">
                      {m.os || "—"}
                    </span>
                  </div>
                  <div className="flex items-center justify-between gap-1 font-mono text-[11px] text-fg-muted">
                    <span className="truncate">{formatAppScope(m.app_scopes)}</span>
                    <span className="shrink-0">
                      {m.ephemeral ? "ephem · " : ""}
                      {m.offered_capabilities.length} caps
                    </span>
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header
        className={cn(
          "flex min-h-12 flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 sm:gap-3 sm:px-4",
          hideMobilePageHeader && "hidden lg:flex",
        )}
      >
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          {!isDesktop && mode === "tokens" && (
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={() => navigate(`/${tenant}/machines${querySuffix}`)}
              aria-label="Back to machines"
            >
              <ArrowLeft />
            </Button>
          )}
          <span className="inline-flex items-center gap-2 text-base font-semibold tracking-tight">
            <Monitor className="h-4 w-4 text-brand-fg" />
            Machines
          </span>
          <Badge variant={onlineCount > 0 ? "ok" : "neutral"} className="font-mono">
            {onlineCount}/{allMachines.length} online
          </Badge>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <AppFilterDropdown
            apps={allAppSummaries}
            selected={selectedApps}
            onChange={setSelectedApps}
          />
          <Button
            variant={mode === "tokens" ? "default" : "secondary"}
            size="sm"
            onClick={() => navigate(`/${tenant}/machines/tokens${querySuffix}`)}
          >
            <KeyRound />
            <span className="hidden sm:inline">Join tokens</span>
            <span className="sm:hidden">Tokens</span>
          </Button>
          <Button variant="default" size="sm" onClick={() => setMintOpen(true)}>
            <Plus />
            <span className="hidden sm:inline">Join machine</span>
            <span className="sm:hidden">Join</span>
          </Button>
          <Button
            variant="ghost"
            size="icon-sm"
            className="sm:h-7 sm:w-auto sm:px-2.5"
            onClick={() => void refreshAll()}
            aria-label="Refresh machines"
          >
            <RefreshCw />
            <span className="hidden sm:inline">Refresh</span>
          </Button>
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        <aside className="hidden shrink-0 border-r border-line-subtle bg-surface lg:flex lg:w-[260px] lg:flex-col xl:w-[276px]">
          {fleetListInner}
        </aside>

        <Sheet open={fleetDrawerOpen} onOpenChange={setFleetDrawerOpen}>
          <SheetContent side="left" className="p-0 lg:hidden">
            <SheetTitle className="border-b border-line-subtle px-4 py-3 text-xs font-semibold uppercase tracking-[0.03em] text-fg-muted">
              Machines ({onlineCount}/{allMachines.length})
            </SheetTitle>
            <div className="min-h-0 flex-1">{fleetListInner}</div>
          </SheetContent>
        </Sheet>

        {showMobileFleetList ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:hidden">
            {fleetListInner}
          </div>
        ) : (
          <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
            {mode === "tokens" ? (
              <JoinTokensPanel
                tenant={tenant}
                apps={allAppSummaries}
                onOpenMint={() => setMintOpen(true)}
              />
            ) : !activeSlug ? (
              <div className="grid flex-1 place-items-center p-6">
                <Card className="max-w-md p-6 text-center">
                  <div className="mx-auto grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-brand-fg">
                    <Monitor className="h-5 w-5" />
                  </div>
                  <h2 className="mt-3 text-sm font-semibold">No machines joined to {tenant}</h2>
                  <p className="mt-1 text-xs text-fg-secondary">
                    Mint a join token and run <code className="font-mono">brevity machine join</code>{" "}
                    on a laptop, server, or container.
                  </p>
                  <div className="mt-4">
                    <Button variant="default" size="sm" onClick={() => setMintOpen(true)}>
                      <Plus />
                      Mint join token
                    </Button>
                  </div>
                </Card>
              </div>
            ) : detailQuery.isLoading || !detail ? (
              <div className="grid flex-1 place-items-center text-xs text-fg-muted">
                Loading machine {activeSlug}...
              </div>
            ) : (
              <>
                <div className="flex items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 sm:px-4 sm:py-2.5">
                  <div className="flex min-w-0 flex-wrap items-center gap-1.5 sm:gap-2">
                    <Button
                      variant="ghost"
                      size="icon-xs"
                      className="lg:hidden"
                      onClick={() => navigate(`/${tenant}/machines${querySuffix}`)}
                      aria-label="Back to machines"
                      title="Back to machines"
                    >
                      <ArrowLeft />
                    </Button>
                    <Button
                      variant="secondary"
                      size="icon-xs"
                      className="lg:hidden"
                      onClick={() => setFleetDrawerOpen(true)}
                      aria-label="Switch machine"
                      title="Switch machine"
                    >
                      <PanelLeft />
                    </Button>
                    <span
                      className={cn(
                        "h-2.5 w-2.5 shrink-0 rounded-full",
                        detail.status === "online" ? "bg-ok" : "bg-fg-muted/50",
                      )}
                    />
                    <h2 className="truncate font-mono text-sm font-semibold">{detail.slug}</h2>
                    <Badge variant={detail.status === "online" ? "ok" : "neutral"} className="font-mono">
                      {detail.status}
                    </Badge>
                    {detail.ephemeral && (
                      <Badge variant="warn" className="hidden font-mono sm:inline-flex">
                        ephemeral
                      </Badge>
                    )}
                    {detail.leases.length > 0 && (
                      <Badge variant="warn" className="font-mono">
                        {detail.leases.length} {detail.leases.length === 1 ? "lease" : "leases"}
                      </Badge>
                    )}
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    {pingResult && pingResult.slug === detail.slug && (
                      <Badge variant={pingResult.ok ? "ok" : "error"} className="font-mono">
                        {pingResult.text}
                      </Badge>
                    )}
                    <Button
                      variant="secondary"
                      size="xs"
                      disabled={pinging}
                      onClick={() => void handlePing()}
                    >
                      <Activity />
                      <span className="hidden sm:inline">{pinging ? "Pinging..." : "Ping"}</span>
                    </Button>
                  </div>
                </div>

                <div className="flex items-center gap-1 overflow-x-auto border-b border-line-subtle bg-surface px-2 sm:px-4">
                  {tabs.map((t) => (
                    <button
                      key={t.id}
                      type="button"
                      onClick={() => selectMachine(detail.slug, t.id)}
                      className={cn(
                        "inline-flex h-9 shrink-0 cursor-pointer items-center gap-1.5 border-b-2 px-2.5 text-xs font-medium transition-colors sm:px-3",
                        activeTab === t.id
                          ? "border-brand text-fg"
                          : "border-transparent text-fg-secondary hover:text-fg",
                      )}
                    >
                      {t.icon}
                      <span className="sm:hidden">{t.shortLabel}</span>
                      <span className="hidden sm:inline">{t.label}</span>
                    </button>
                  ))}
                </div>

                {activeTab === "terminal" ? (
                  <TerminalTab tenant={tenant} detail={detail} />
                ) : activeTab === "files" ? (
                  <MachineFilesTab tenant={tenant} detail={detail} />
                ) : activeTab === "screen" ? (
                  <ScreenTab tenant={tenant} detail={detail} />
                ) : activeTab === "services" ? (
                  <ServicesTab tenant={tenant} detail={detail} />
                ) : (
                  <OverviewTab
                    tenant={tenant}
                    detail={detail}
                    onRevoked={() => navigate(`/${tenant}/machines${querySuffix}`)}
                  />
                )}
              </>
            )}
          </section>
        )}
      </div>

      {mintOpen && (
        <MintJoinTokenModal
          tenant={tenant}
          apps={allAppSummaries}
          onClose={() => setMintOpen(false)}
        />
      )}
    </div>
  );
}
