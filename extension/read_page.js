(function (root) {
  if (root.__brevityReadPage) {
    return;
  }

  const INTERACTIVE_SELECTOR = [
    "a[href]",
    "button",
    "input",
    "textarea",
    "select",
    '[contenteditable="true"]',
    '[role="button"]',
    '[role="link"]',
    '[role="textbox"]',
    '[role="tab"]',
    '[role="menuitem"]',
    '[role="checkbox"]',
    '[role="switch"]',
    '[role="option"]',
  ].join(",");

  const FULL_SELECTOR = `${INTERACTIVE_SELECTOR},h1,h2,h3,article`;

  function cleanText(raw, maxLen) {
    const collapsed = String(raw || "")
      .replace(/\r/g, "")
      .replace(/[ \t]+/g, " ")
      .replace(/\n{3,}/g, "\n\n")
      .trim();
    if (!maxLen || collapsed.length <= maxLen) {
      return collapsed;
    }
    return collapsed.slice(0, maxLen);
  }

  function isElementVisible(el, win) {
    const style = win && typeof win.getComputedStyle === "function" ? win.getComputedStyle(el) : null;
    if (style) {
      if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
        return false;
      }
    }
    const r = el.getBoundingClientRect ? el.getBoundingClientRect() : { width: 0, height: 0 };
    return r.width > 0 && r.height > 0;
  }

  function elementRole(el) {
    const explicit = el.getAttribute && el.getAttribute("role");
    if (explicit) {
      return explicit.trim().toLowerCase();
    }
    const tag = String(el.tagName || "").toLowerCase();
    if (tag === "a") return "link";
    if (tag === "button") return "button";
    if (tag === "textarea") return "textbox";
    if (tag === "select") return "combobox";
    if (tag === "article") return "article";
    if (tag === "h1" || tag === "h2" || tag === "h3") return "heading";
    if (tag === "input") {
      const t = String((el.getAttribute && el.getAttribute("type")) || "text").toLowerCase();
      if (t === "checkbox") return "checkbox";
      if (t === "radio") return "radio";
      if (t === "submit" || t === "button") return "button";
      return "textbox";
    }
    if (el.getAttribute && el.getAttribute("contenteditable") === "true") {
      return "textbox";
    }
    return tag || "generic";
  }

  function elementName(el) {
    const get = (attr) => (el.getAttribute && el.getAttribute(attr)) || "";
    const candidates = [
      get("aria-label"),
      get("placeholder"),
      get("title"),
      get("alt"),
      el.innerText || el.textContent || "",
    ];
    for (const c of candidates) {
      const cleaned = cleanText(c, 140).replace(/\n/g, " ");
      if (cleaned) {
        return cleaned;
      }
    }
    return "";
  }

  function getScrollMetrics(doc, win) {
    const de = doc.documentElement || {};
    const body = doc.body || {};
    const vw = Number(win.innerWidth) || 0;
    const vh = Number(win.innerHeight) || 0;
    const sx = Math.round(Number(win.scrollX) || 0);
    const sy = Math.round(Number(win.scrollY) || 0);
    const sh = Math.max(Number(de.scrollHeight) || 0, Number(body.scrollHeight) || 0, vh);
    const maxY = Math.max(0, sh - vh);
    const percent = maxY > 0 ? Math.min(100, Math.max(0, Math.round((sy / maxY) * 100))) : 100;
    return {
      viewport: { width: vw, height: vh },
      scroll: { x: sx, y: sy, max_y: maxY, percent },
    };
  }

  function extractFrom(doc, win, refMap, opts) {
    const o = opts || {};
    const mode = o.mode === "interactive" || o.mode === "text" ? o.mode : "full";
    const maxChars = Math.max(200, Math.min(200000, Number(o.max_chars) || 16000));
    const includeHidden = Boolean(o.include_hidden);
    const scope = o.selector ? doc.querySelector(o.selector) : doc.body || doc.documentElement;
    const metrics = getScrollMetrics(doc, win);
    const vw = metrics.viewport.width;
    const vh = metrics.viewport.height;

    refMap.clear();
    const elements = [];
    if (scope && mode !== "text") {
      const selector = mode === "interactive" ? INTERACTIVE_SELECTOR : FULL_SELECTOR;
      const nodes = scope.querySelectorAll ? Array.from(scope.querySelectorAll(selector)) : [];
      let seq = 0;
      for (const el of nodes) {
        if (elements.length >= 250) {
          break;
        }
        if (!includeHidden && !isElementVisible(el, win)) {
          continue;
        }
        const r = el.getBoundingClientRect
          ? el.getBoundingClientRect()
          : { left: 0, top: 0, width: 0, height: 0 };
        const ref = `e${++seq}`;
        refMap.set(ref, typeof WeakRef === "function" ? new WeakRef(el) : el);
        const rx = Math.round(r.left || 0);
        const ry = Math.round(r.top || 0);
        const rw = Math.round(r.width || 0);
        const rh = Math.round(r.height || 0);
        const inViewport = rx + rw > 0 && ry + rh > 0 && rx < vw && ry < vh;
        const checkedAttr = el.getAttribute && el.getAttribute("aria-checked");
        let checked = null;
        if (typeof el.checked === "boolean" && String(el.tagName || "").toLowerCase() === "input") {
          checked = el.checked;
        } else if (checkedAttr === "true" || checkedAttr === "false") {
          checked = checkedAttr === "true";
        }
        elements.push({
          ref,
          role: elementRole(el),
          tag: String(el.tagName || "").toLowerCase(),
          name: elementName(el),
          testid: (el.getAttribute && el.getAttribute("data-testid")) || "",
          href: (el.getAttribute && el.getAttribute("href")) || "",
          value: typeof el.value === "string" ? el.value.slice(0, 120) : "",
          checked,
          disabled: Boolean(el.disabled || (el.getAttribute && el.getAttribute("aria-disabled") === "true")),
          rect: { x: rx, y: ry, w: rw, h: rh },
          in_viewport: inViewport,
        });
      }
    }

    let text = "";
    let truncated = false;
    if (scope && mode !== "interactive") {
      const raw = cleanText(scope.innerText || scope.textContent || "", 0);
      truncated = raw.length > maxChars;
      text = truncated ? raw.slice(0, maxChars) : raw;
    }

    return {
      url: String((win.location && win.location.href) || ""),
      title: String(doc.title || ""),
      viewport: metrics.viewport,
      scroll: metrics.scroll,
      elements,
      text,
      truncated,
    };
  }

  function derefElement(refMap, ref) {
    if (!ref || !refMap.has(ref)) {
      return null;
    }
    const stored = refMap.get(ref);
    const el = stored && typeof stored.deref === "function" ? stored.deref() : stored;
    if (!el || el.isConnected === false) {
      return null;
    }
    return el;
  }

  function resolveTargetFrom(doc, win, refMap, params) {
    const p = params || {};
    let el = null;
    if (p.ref) {
      el = derefElement(refMap, String(p.ref));
    }
    if (!el && p.selector) {
      el = doc.querySelector(String(p.selector));
    }
    const metrics = getScrollMetrics(doc, win);
    if (!el) {
      return { found: false, viewport: metrics.viewport, scroll: metrics.scroll };
    }
    const r = el.getBoundingClientRect
      ? el.getBoundingClientRect()
      : { left: 0, top: 0, width: 0, height: 0 };
    const rect = {
      x: Math.round(r.left || 0),
      y: Math.round(r.top || 0),
      w: Math.round(r.width || 0),
      h: Math.round(r.height || 0),
    };
    const vh = metrics.viewport.height || 800;
    const cy = rect.y + rect.h / 2;
    const inBand = rect.w > 0 && rect.h > 0 && cy >= vh * 0.15 && cy <= vh * 0.85;
    return {
      found: true,
      rect,
      in_band: inBand,
      viewport: metrics.viewport,
      scroll: metrics.scroll,
    };
  }

  function collectItemsFrom(doc, win, opts) {
    const o = opts || {};
    const metrics = getScrollMetrics(doc, win);
    const scope = o.selector ? doc.querySelector(o.selector) : doc.body || doc.documentElement;
    const items = [];
    if (scope && scope.querySelectorAll) {
      let nodes = Array.from(scope.querySelectorAll(o.item_selector || "article"));
      if (nodes.length === 0) {
        nodes = Array.from(scope.querySelectorAll("h1,h2,h3,p,li"));
      }
      for (const el of nodes) {
        if (!isElementVisible(el, win)) {
          continue;
        }
        const txt = cleanText(el.innerText || el.textContent || "", 1200);
        if (!txt || txt.length < 4) {
          continue;
        }
        const links = [];
        if (el.querySelectorAll) {
          const anchors = Array.from(el.querySelectorAll("a[href]"));
          for (const a of anchors) {
            const href = a.getAttribute("href") || "";
            if (href && !links.includes(href)) {
              links.push(href);
            }
            if (links.length >= 6) {
              break;
            }
          }
        }
        const statusLink = links.find((l) => /\/status\/\d+/.test(l));
        const key = statusLink ? statusLink.split("?")[0] : txt.slice(0, 140).toLowerCase();
        items.push({ key, text: txt, links });
      }
    }
    return {
      url: String((win.location && win.location.href) || ""),
      title: String(doc.title || ""),
      viewport: metrics.viewport,
      scroll: metrics.scroll,
      items,
    };
  }

  const refMap = root.__brevityRefMap instanceof Map ? root.__brevityRefMap : new Map();
  root.__brevityRefMap = refMap;

  const api = {
    extract(opts) {
      return extractFrom(document, window, refMap, opts);
    },
    resolveTarget(params) {
      return resolveTargetFrom(document, window, refMap, params);
    },
    collectItems(opts) {
      return collectItemsFrom(document, window, opts);
    },
    extractFrom,
    resolveTargetFrom,
    collectItemsFrom,
  };

  root.__brevityReadPage = api;
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : self);
