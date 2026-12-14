const test = require("node:test");
const assert = require("node:assert/strict");
const RP = require("../read_page.js");

function makeElement(spec) {
  const attrs = spec.attrs || {};
  return {
    tagName: (spec.tag || "div").toUpperCase(),
    innerText: spec.text || "",
    textContent: spec.text || "",
    value: spec.value,
    checked: spec.checked,
    disabled: Boolean(spec.disabled),
    isConnected: spec.connected !== false,
    _style: spec.style || { display: "block", visibility: "visible", opacity: "1" },
    _rect: spec.rect || { left: 20, top: 40, width: 100, height: 32 },
    _children: spec.children || [],
    getAttribute(k) {
      return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
    },
    getBoundingClientRect() {
      return this._rect;
    },
    querySelectorAll(sel) {
      const results = [];
      const parts = sel.split(",").map((s) => s.trim());
      const matches = (el) => {
        const tag = el.tagName.toLowerCase();
        return parts.some((p) => {
          if (p === "a[href]") return tag === "a" && Boolean(el.getAttribute("href"));
          if (p.startsWith("[role=")) {
            const want = p.slice(7, -2);
            return el.getAttribute("role") === want;
          }
          if (p === '[contenteditable="true"]') return el.getAttribute("contenteditable") === "true";
          return tag === p;
        });
      };
      const walk = (list) => {
        for (const child of list) {
          if (matches(child)) results.push(child);
          if (child._children && child._children.length > 0) walk(child._children);
        }
      };
      walk(this._children);
      return results;
    },
    querySelector(sel) {
      if (sel === '[data-testid="like"]') {
        return this._children.find((c) => c.getAttribute("data-testid") === "like") || null;
      }
      return this.querySelectorAll(sel)[0] || null;
    },
  };
}

test("extractFrom assigns refs, filters hidden elements, and truncates text", () => {
  const likeBtn = makeElement({
    tag: "button",
    attrs: { "aria-label": "Like", "data-testid": "like" },
    rect: { left: 100, top: 300, width: 36, height: 36 },
  });
  const hiddenBtn = makeElement({
    tag: "button",
    text: "Hidden",
    style: { display: "none", visibility: "visible", opacity: "1" },
  });
  const offscreenBtn = makeElement({
    tag: "button",
    text: "Load more",
    rect: { left: 100, top: 1400, width: 120, height: 40 },
  });
  const body = makeElement({
    tag: "body",
    text: "x".repeat(500),
    children: [likeBtn, hiddenBtn, offscreenBtn],
  });
  const doc = {
    title: "Home / X",
    body,
    documentElement: { scrollHeight: 2000 },
    querySelector: (s) => body.querySelector(s),
  };
  const win = {
    location: { href: "https://x.com/home" },
    innerWidth: 1280,
    innerHeight: 860,
    scrollX: 0,
    scrollY: 200,
    getComputedStyle: (el) => el._style,
  };
  const refMap = new Map();

  const res = RP.extractFrom(doc, win, refMap, { mode: "full", max_chars: 250 });
  assert.equal(res.url, "https://x.com/home");
  assert.equal(res.elements.length, 2);
  assert.equal(res.elements[0].ref, "e1");
  assert.equal(res.elements[0].testid, "like");
  assert.equal(res.elements[0].in_viewport, true);
  assert.equal(res.elements[1].ref, "e2");
  assert.equal(res.elements[1].in_viewport, false);
  assert.equal(res.truncated, true);
  assert.equal(res.text.length, 250);

  const resolvedRef = RP.resolveTargetFrom(doc, win, refMap, { ref: "e1" });
  assert.equal(resolvedRef.found, true);
  assert.equal(resolvedRef.in_band, true);
  assert.equal(resolvedRef.rect.x, 100);

  const resolvedOff = RP.resolveTargetFrom(doc, win, refMap, { ref: "e2" });
  assert.equal(resolvedOff.found, true);
  assert.equal(resolvedOff.in_band, false);
});

test("collectItemsFrom extracts article cards keyed by status permalink", () => {
  const link = makeElement({
    tag: "a",
    attrs: { href: "/alice/status/99112233?s=20" },
    text: "2m",
  });
  const art = makeElement({
    tag: "article",
    text: "Alice: testing aws cloudtrail detections in clickhouse",
    children: [link],
  });
  const body = makeElement({ tag: "body", children: [art] });
  const doc = {
    title: "Home / X",
    body,
    documentElement: { scrollHeight: 1600 },
    querySelector: () => body,
  };
  const win = {
    location: { href: "https://x.com/home" },
    innerWidth: 1280,
    innerHeight: 860,
    scrollX: 0,
    scrollY: 0,
    getComputedStyle: (el) => el._style,
  };

  const snap = RP.collectItemsFrom(doc, win, {});
  assert.equal(snap.items.length, 1);
  assert.equal(snap.items[0].key, "/alice/status/99112233");
  assert.ok(snap.items[0].text.includes("clickhouse"));
});
