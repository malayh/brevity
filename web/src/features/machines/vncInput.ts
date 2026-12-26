export const TRACKPAD_GAIN = 1.35;
export const EDGE_PAN_MARGIN = 36;
export const EDGE_PAN_MAX_DELTA = 24;

export interface VncKeySpec {
  keysym: number;
  code: string | null;
}

export type ModifierKeyName = "Control" | "Alt" | "Super";

export const MODIFIER_KEYS: Record<ModifierKeyName, VncKeySpec> = {
  Control: { keysym: 0xffe3, code: "ControlLeft" },
  Alt: { keysym: 0xffe9, code: "AltLeft" },
  Super: { keysym: 0xffeb, code: "MetaLeft" },
};

export const SPECIAL_KEYS: Record<string, VncKeySpec> = {
  Escape: { keysym: 0xff1b, code: "Escape" },
  Tab: { keysym: 0xff09, code: "Tab" },
  Enter: { keysym: 0xff0d, code: "Enter" },
  Backspace: { keysym: 0xff08, code: "Backspace" },
  Delete: { keysym: 0xffff, code: "Delete" },
  ArrowLeft: { keysym: 0xff51, code: "ArrowLeft" },
  ArrowUp: { keysym: 0xff52, code: "ArrowUp" },
  ArrowRight: { keysym: 0xff53, code: "ArrowRight" },
  ArrowDown: { keysym: 0xff54, code: "ArrowDown" },
  Home: { keysym: 0xff50, code: "Home" },
  End: { keysym: 0xff57, code: "End" },
  PageUp: { keysym: 0xff55, code: "PageUp" },
  PageDown: { keysym: 0xff56, code: "PageDown" },
};

export function charToKeysym(ch: string): VncKeySpec | null {
  if (!ch) return null;
  if (ch === "\n" || ch === "\r") return SPECIAL_KEYS.Enter;
  if (ch === "\t") return SPECIAL_KEYS.Tab;
  const cp = ch.codePointAt(0);
  if (cp === undefined) return null;
  if (cp >= 0x20 && cp <= 0x7e) {
    return { keysym: cp, code: null };
  }
  if (cp >= 0xa0) {
    return { keysym: 0x01000000 | cp, code: null };
  }
  return null;
}

export function releaseNoVncCapture(
  canvas: HTMLCanvasElement,
  clientX: number,
  clientY: number,
): void {
  const proxy = document.getElementById("noVNC_mouse_capture_elem");
  const ev = new MouseEvent("mouseup", {
    clientX,
    clientY,
    buttons: 0,
    bubbles: false,
    cancelable: true,
  });
  if (proxy && proxy.style.display !== "none") {
    proxy.dispatchEvent(ev);
  } else {
    canvas.dispatchEvent(ev);
  }
}

export function forceReleaseNoVncCapture(): void {
  const proxy = document.getElementById("noVNC_mouse_capture_elem");
  if (proxy && proxy.style.display !== "none") {
    proxy.dispatchEvent(
      new MouseEvent("mouseup", {
        clientX: 0,
        clientY: 0,
        buttons: 0,
        bubbles: false,
        cancelable: true,
      }),
    );
  }
}

export function dispatchCanvasMouse(
  canvas: HTMLCanvasElement,
  type: "mousemove" | "mousedown" | "mouseup",
  clientX: number,
  clientY: number,
  buttons: number,
): void {
  if (type === "mouseup") {
    releaseNoVncCapture(canvas, clientX, clientY);
    return;
  }
  canvas.dispatchEvent(
    new MouseEvent(type, {
      clientX,
      clientY,
      buttons,
      bubbles: false,
      cancelable: true,
    }),
  );
}

export function dispatchCanvasWheel(
  canvas: HTMLCanvasElement,
  clientX: number,
  clientY: number,
  deltaX: number,
  deltaY: number,
): void {
  canvas.dispatchEvent(
    new WheelEvent("wheel", {
      clientX,
      clientY,
      deltaX,
      deltaY,
      deltaMode: 0,
      bubbles: false,
      cancelable: true,
    }),
  );
}
