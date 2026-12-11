declare module "@novnc/novnc" {
  export default class RFB {
    constructor(target: HTMLElement, url: string, options?: Record<string, unknown>);
    viewOnly: boolean;
    scaleViewport: boolean;
    resizeSession: boolean;
    addEventListener(type: string, listener: (ev: CustomEvent) => void): void;
    removeEventListener(type: string, listener: (ev: CustomEvent) => void): void;
    sendCredentials(creds: { username?: string; password?: string; target?: string }): void;
    sendCtrlAltDel(): void;
    disconnect(): void;
  }
}
