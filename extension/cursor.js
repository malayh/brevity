(function () {
  if (globalThis.__brevityCursor) {
    return;
  }
  const rootEl = document.documentElement || document.body;
  if (!rootEl) {
    return;
  }
  const host = document.createElement("div");
  host.style.position = "fixed";
  host.style.inset = "0";
  host.style.pointerEvents = "none";
  host.style.zIndex = "2147483647";
  host.style.overflow = "hidden";
  const shadow = host.attachShadow({ mode: "closed" });

  const style = document.createElement("style");
  style.textContent = [
    ".ptr{position:fixed;left:0;top:0;width:22px;height:22px;transform:translate3d(-100px,-100px,0);transition:transform 16ms linear;will-change:transform;filter:drop-shadow(0 1px 2px rgba(0,0,0,0.45));}",
    ".rpl{position:fixed;left:0;top:0;width:28px;height:28px;margin-left:-14px;margin-top:-14px;border-radius:50%;border:2px solid #0ea5e9;opacity:0;transform:translate3d(-100px,-100px,0) scale(0.35);pointer-events:none;}",
    ".rpl.on{animation:brv-rpl 320ms ease-out forwards;}",
    "@keyframes brv-rpl{0%{opacity:0.95;transform:translate3d(var(--bx),var(--by),0) scale(0.35);}100%{opacity:0;transform:translate3d(var(--bx),var(--by),0) scale(1.35);}}",
  ].join("");

  const ptr = document.createElement("div");
  ptr.className = "ptr";
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "22");
  svg.setAttribute("height", "22");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", "M3 2l7.2 19 2.7-7.1L20 11.2 3 2z");
  path.setAttribute("fill", "#0ea5e9");
  path.setAttribute("stroke", "#ffffff");
  path.setAttribute("stroke-width", "1.6");
  path.setAttribute("stroke-linejoin", "round");
  svg.appendChild(path);
  ptr.appendChild(svg);

  const rpl = document.createElement("div");
  rpl.className = "rpl";

  shadow.appendChild(style);
  shadow.appendChild(rpl);
  shadow.appendChild(ptr);
  rootEl.appendChild(host);

  globalThis.__brevityCursor = {
    move(x, y) {
      ptr.style.transform = `translate3d(${Math.round(x)}px,${Math.round(y)}px,0)`;
    },
    click(x, y) {
      const rx = Math.round(x);
      const ry = Math.round(y);
      ptr.style.transform = `translate3d(${rx}px,${ry}px,0)`;
      rpl.style.setProperty("--bx", `${rx}px`);
      rpl.style.setProperty("--by", `${ry}px`);
      rpl.classList.remove("on");
      void rpl.offsetWidth;
      rpl.classList.add("on");
    },
    destroy() {
      host.remove();
      delete globalThis.__brevityCursor;
    },
  };
})();
