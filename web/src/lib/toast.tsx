import { createContext, useCallback, useContext, useState, type ReactNode } from "react";

type Tone = "ok" | "warn" | "error";

interface ToastItem {
  id: number;
  message: string;
  tone: Tone;
}

interface ToastCtx {
  push: (message: string, tone?: Tone) => void;
}

const Ctx = createContext<ToastCtx>({ push: () => {} });

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);

  const push = useCallback((message: string, tone: Tone = "ok") => {
    const id = Date.now() + Math.random();
    setItems((prev) => [...prev, { id, message, tone }]);
    window.setTimeout(() => {
      setItems((prev) => prev.filter((item) => item.id !== id));
    }, 3400);
  }, []);

  return (
    <Ctx.Provider value={{ push }}>
      {children}
      <div className="fixed right-4 bottom-4 z-50 flex flex-col gap-2">
        {items.map((item) => (
          <div
            key={item.id}
            className="flex items-center gap-2 rounded-lg border border-line-strong bg-overlay px-3.5 py-2.5 text-xs text-fg shadow-xl"
          >
            <span
              className="h-2 w-2 shrink-0 rounded-full"
              style={{
                background:
                  item.tone === "error"
                    ? "var(--brv-error)"
                    : item.tone === "warn"
                      ? "var(--brv-warn)"
                      : "var(--brv-brand)",
              }}
            />
            <span>{item.message}</span>
          </div>
        ))}
      </div>
    </Ctx.Provider>
  );
}

export function useToast() {
  return useContext(Ctx);
}
