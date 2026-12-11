import { useEffect, useRef, useState, type FormEvent } from "react";
import { Terminal as XTerm } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { AlertTriangle, Play, RefreshCw, Square, Terminal } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useTheme } from "@/lib/theme";
import {
  buildWsUrl,
  createWsTicketApi,
  execMachineStreamApi,
  type MachineDetailResponse,
} from "./api";

const DEFAULT_CWD = "__default__";

export function TerminalTab({
  tenant,
  detail,
}: {
  tenant: string;
  detail: MachineDetailResponse;
}) {
  const { theme } = useTheme();
  const online = detail.status === "online";
  const hasPty = detail.offered_capabilities.includes("pty");
  const hasExec = detail.offered_capabilities.includes("exec");

  const [mode, setMode] = useState<"pty" | "exec">(hasPty ? "pty" : "exec");
  const [cwdChoice, setCwdChoice] = useState<string>(DEFAULT_CWD);
  const [connState, setConnState] = useState<"idle" | "connecting" | "open" | "closed" | "error">(
    "idle",
  );
  const [connError, setConnError] = useState<string | null>(null);
  const [dims, setDims] = useState({ cols: 80, rows: 24 });
  const [reconnectSeq, setReconnectSeq] = useState(0);

  const [execCmd, setExecCmd] = useState("uname -a && pwd");
  const [execRunning, setExecRunning] = useState(false);
  const [execLines, setExecLines] = useState<Array<{ kind: string; text: string }>>([]);
  const [execExit, setExecExit] = useState<number | null>(null);
  const execAbortRef = useRef<AbortController | null>(null);

  const termHostRef = useRef<HTMLDivElement>(null);
  const wsRef = useRef<WebSocket | null>(null);

  const execLease = detail.leases.find((l) => l.surface === "exec" || l.surface === "all");

  useEffect(() => {
    if (mode !== "pty" || !online || !hasPty) return;
    const host = termHostRef.current;
    if (!host) return;

    let disposed = false;
    setConnState("connecting");
    setConnError(null);

    const term = new XTerm({
      cursorBlink: true,
      fontFamily: '"Geist Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      fontSize: 13,
      theme:
        theme === "light"
          ? { background: "#f8faf9", foreground: "#1e293b", cursor: "#0d9488" }
          : { background: "#0f1416", foreground: "#f1f3f1", cursor: "#2dd4bf" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    fit.fit();
    const initCols = term.cols || 80;
    const initRows = term.rows || 24;
    setDims({ cols: initCols, rows: initRows });

    const encoder = new TextEncoder();
    const decoder = new TextDecoder();

    const resizeObs = new ResizeObserver(() => {
      if (disposed) return;
      try {
        fit.fit();
        const cols = term.cols || 80;
        const rows = term.rows || 24;
        setDims({ cols, rows });
        const ws = wsRef.current;
        if (ws && ws.readyState === WebSocket.OPEN) {
          ws.send(JSON.stringify({ type: "resize", cols, rows }));
        }
      } catch {
        return;
      }
    });
    resizeObs.observe(host);

    const dataDisp = term.onData((data) => {
      const ws = wsRef.current;
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(encoder.encode(data));
      }
    });

    (async () => {
      try {
        const { ticket } = await createWsTicketApi(tenant, detail.slug, "pty");
        if (disposed) return;
        const url = buildWsUrl(`/v1/machines/${encodeURIComponent(detail.slug)}/pty`, {
          ticket,
          cols: initCols,
          rows: initRows,
          cwd: cwdChoice === DEFAULT_CWD ? undefined : cwdChoice,
        });
        const ws = new WebSocket(url);
        ws.binaryType = "arraybuffer";
        wsRef.current = ws;

        ws.onopen = () => {
          if (disposed) {
            ws.close();
            return;
          }
          setConnState("open");
          term.focus();
        };

        ws.onmessage = (ev) => {
          if (disposed) return;
          if (ev.data instanceof ArrayBuffer) {
            term.write(decoder.decode(new Uint8Array(ev.data), { stream: true }));
          } else if (typeof ev.data === "string") {
            try {
              const msg = JSON.parse(ev.data) as {
                type?: string;
                code?: number;
                message?: string;
              };
              if (msg.type === "exit") {
                term.writeln(`\r\n[process exited with code ${msg.code ?? 0}]`);
              } else if (msg.type === "error") {
                setConnError(msg.message || "PTY error");
                term.writeln(`\r\n[error: ${msg.message || "unknown"}]`);
              }
            } catch {
              term.write(ev.data);
            }
          }
        };

        ws.onerror = () => {
          if (!disposed) {
            setConnState("error");
            setConnError("WebSocket connection failed. Check active leases or machine status.");
          }
        };

        ws.onclose = () => {
          if (!disposed) {
            setConnState((prev) => (prev === "error" ? prev : "closed"));
          }
        };
      } catch (err) {
        if (!disposed) {
          setConnState("error");
          setConnError(err instanceof Error ? err.message : "Failed to open PTY");
        }
      }
    })();

    return () => {
      disposed = true;
      resizeObs.disconnect();
      dataDisp.dispose();
      const ws = wsRef.current;
      wsRef.current = null;
      if (ws) ws.close();
      term.dispose();
    };
  }, [tenant, detail.slug, mode, online, hasPty, cwdChoice, reconnectSeq, theme]);

  const sendSigint = () => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ type: "signal", signal: "SIGINT" }));
    }
  };

  const runOneShot = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = execCmd.trim();
    if (!trimmed || execRunning || !online || !hasExec) return;
    setExecRunning(true);
    setExecExit(null);
    setExecLines([{ kind: "cmd", text: `$ ${trimmed}` }]);
    const ctrl = new AbortController();
    execAbortRef.current = ctrl;
    try {
      await execMachineStreamApi(
        tenant,
        detail.slug,
        {
          cmd: [trimmed],
          shell: true,
          cwd: cwdChoice === DEFAULT_CWD ? "" : cwdChoice,
          timeout_secs: 60,
        },
        (ev) => {
          if (ev.type === "stdout" || ev.type === "stderr") {
            setExecLines((prev) => [...prev, { kind: ev.type, text: ev.data || "" }]);
          } else if (ev.type === "exit") {
            setExecExit(ev.exit_code ?? 0);
          } else if (ev.type === "error") {
            setExecLines((prev) => [...prev, { kind: "stderr", text: ev.message || "Exec error" }]);
          }
        },
        ctrl.signal,
      );
    } catch (err) {
      if (!ctrl.signal.aborted) {
        setExecLines((prev) => [
          ...prev,
          { kind: "stderr", text: err instanceof Error ? err.message : "Exec failed" },
        ]);
      }
    } finally {
      execAbortRef.current = null;
      setExecRunning(false);
    }
  };

  if (!online) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-xs text-fg-muted">
        Machine is offline. Terminal and command execution require an active tunnel.
      </div>
    );
  }

  if (!hasPty && !hasExec) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-xs text-fg-muted">
        This machine does not advertise <code className="mx-1 font-mono">pty</code> or{" "}
        <code className="mx-1 font-mono">exec</code> in <code className="mx-1 font-mono">machine.toml</code>.
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-4">
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <Tabs value={mode} onValueChange={(v) => setMode(v as "pty" | "exec")}>
            <TabsList>
              <TabsTrigger value="pty" disabled={!hasPty}>
                Interactive PTY
              </TabsTrigger>
              <TabsTrigger value="exec" disabled={!hasExec}>
                One-shot Exec
              </TabsTrigger>
            </TabsList>
          </Tabs>

          {detail.fs_roots.length > 0 && (
            <Select value={cwdChoice} onValueChange={setCwdChoice}>
              <SelectTrigger uiSize="sm" aria-label="Working directory" className="w-40 font-mono">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={DEFAULT_CWD}>default cwd</SelectItem>
                {detail.fs_roots.map((r) => (
                  <SelectItem key={r.name} value={r.name} className="font-mono">
                    root: {r.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}

          {mode === "pty" && (
            <Badge
              variant={connState === "open" ? "ok" : connState === "error" ? "error" : "neutral"}
              className="font-mono"
            >
              {connState} · {dims.cols}×{dims.rows}
            </Badge>
          )}
        </div>

        {mode === "pty" && (
          <div className="flex items-center gap-1.5">
            <Button
              variant="secondary"
              size="xs"
              disabled={connState !== "open"}
              onClick={sendSigint}
            >
              Ctrl+C
            </Button>
            <Button
              variant="secondary"
              size="xs"
              onClick={() => setReconnectSeq((n) => n + 1)}
            >
              <RefreshCw />
              Reconnect
            </Button>
          </div>
        )}
      </div>

      {execLease && (
        <div className="flex items-center gap-2 rounded-[6px] border border-[var(--brv-warn-border)] bg-[var(--brv-warn-subtle)] px-3 py-2 text-xs text-warn">
          <AlertTriangle className="h-4 w-4 shrink-0" />
          <span>
            Surface <code className="font-mono">{execLease.surface}</code> is currently leased by{" "}
            <code className="font-mono font-semibold">{execLease.holder_agent_id}</code>. Release
            it in Overview &amp; Leases if execution returns 409 Conflict.
          </span>
        </div>
      )}

      {mode === "pty" ? (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-[8px] border border-line bg-surface">
          {connError && (
            <div className="border-b border-error-border bg-error-subtle px-3 py-2 text-xs text-error">
              {connError}
            </div>
          )}
          <div ref={termHostRef} className="min-h-[320px] flex-1 overflow-hidden p-2" />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden">
          <form onSubmit={runOneShot} className="flex items-center gap-2">
            <div className="relative flex-1">
              <Terminal className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
              <Input
                value={execCmd}
                onChange={(e) => setExecCmd(e.target.value)}
                placeholder="Shell command to execute..."
                className="pl-8 font-mono"
              />
            </div>
            {execRunning ? (
              <Button
                type="button"
                variant="destructive"
                size="sm"
                onClick={() => execAbortRef.current?.abort()}
              >
                <Square />
                Stop
              </Button>
            ) : (
              <Button type="submit" variant="default" size="sm">
                <Play />
                Run
              </Button>
            )}
            {execExit !== null && (
              <Badge variant={execExit === 0 ? "ok" : "error"} className="font-mono">
                exit {execExit}
              </Badge>
            )}
          </form>

          <pre className="min-h-[260px] flex-1 overflow-auto rounded-[8px] border border-line bg-editor-bg p-3.5 font-mono text-xs leading-5">
            {execLines.length === 0 ? (
              <span className="text-fg-muted">
                Enter a shell command above and press Run to stream stdout and stderr.
              </span>
            ) : (
              execLines.map((line, i) => (
                <span
                  key={i}
                  className={
                    line.kind === "cmd"
                      ? "block font-semibold text-brand-fg"
                      : line.kind === "stderr"
                        ? "text-error"
                        : "text-fg"
                  }
                >
                  {line.text}
                  {line.kind === "cmd" ? "\n" : ""}
                </span>
              ))
            )}
          </pre>
        </div>
      )}
    </div>
  );
}
