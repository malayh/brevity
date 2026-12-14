const test = require("node:test");
const assert = require("node:assert/strict");
const H = require("../humanize.js");

function makeRng(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

test("planMousePath curves smoothly with bounded duration and exact endpoint", () => {
  const rng = makeRng(42);
  const path = H.planMousePath({ x: 100, y: 120 }, { x: 680, y: 490 }, { rng });
  assert.ok(path.length >= 8 && path.length <= 40);
  const last = path[path.length - 1];
  assert.equal(last.x, 680);
  assert.equal(last.y, 490);
  const totalDelay = path.reduce((a, p) => a + p.delayMs, 0);
  assert.ok(totalDelay >= 100 && totalDelay <= 700, `unexpected totalDelay=${totalDelay}`);

  let maxPerp = 0;
  const dx = 580;
  const dy = 370;
  const dist = Math.hypot(dx, dy);
  for (const pt of path) {
    const perp = Math.abs((pt.x - 100) * (-dy / dist) + (pt.y - 120) * (dx / dist));
    if (perp > maxPerp) maxPerp = perp;
  }
  assert.ok(maxPerp > 8, `expected curved arc, maxPerp=${maxPerp}`);
});

test("planMousePath short hop stays single-step", () => {
  const path = H.planMousePath({ x: 200, y: 200 }, { x: 204, y: 203 }, { rng: makeRng(7) });
  assert.equal(path.length, 1);
  assert.equal(path[0].x, 204);
  assert.equal(path[0].y, 203);
});

test("pickClickPoint stays inside middle 60 percent of element box", () => {
  const rng = makeRng(99);
  const rect = { x: 100, y: 200, w: 120, h: 40 };
  for (let i = 0; i < 100; i++) {
    const pt = H.pickClickPoint(rect, { rng });
    assert.ok(pt.x >= 124 && pt.x <= 196, `x out of bounds: ${pt.x}`);
    assert.ok(pt.y >= 208 && pt.y <= 232, `y out of bounds: ${pt.y}`);
  }
});

test("planScrollTicks sums exactly to target delta with multiple decaying ticks", () => {
  const rng = makeRng(17);
  for (const [dx, dy] of [
    [0, 600],
    [0, -450],
    [320, 820],
  ]) {
    const ticks = H.planScrollTicks(dx, dy, { rng });
    assert.ok(ticks.length >= 5 && ticks.length <= 14);
    assert.equal(ticks.reduce((a, t) => a + t.dx, 0), dx);
    assert.equal(ticks.reduce((a, t) => a + t.dy, 0), dy);
    assert.ok(Math.abs(ticks[0].dy) >= Math.abs(ticks[ticks.length - 1].dy));
  }
});

test("resolveKeySpec sets physical codes and Shift modifier accurately", () => {
  const lower = H.resolveKeySpec("a");
  assert.equal(lower.code, "KeyA");
  assert.equal(lower.vk, 65);
  assert.equal(lower.modifiers, 0);

  const upper = H.resolveKeySpec("A");
  assert.equal(upper.code, "KeyA");
  assert.equal(upper.modifiers, 8);

  const at = H.resolveKeySpec("@");
  assert.equal(at.code, "Digit2");
  assert.equal(at.vk, 50);
  assert.equal(at.modifiers, 8);

  const enter = H.resolveKeySpec("\n");
  assert.equal(enter.code, "Enter");
  assert.equal(enter.vk, 13);

  assert.equal(H.resolveKeySpec("🔥"), null);
});

test("planTypingSequence respects maxDurationMs ceiling and handles unicode", () => {
  const rng = makeRng(123);
  const shortSeq = H.planTypingSequence("Hi! 🚀", { rng });
  assert.equal(shortSeq[0].kind, "key");
  assert.equal(shortSeq[0].modifiers, 8);
  assert.equal(shortSeq[shortSeq.length - 1].kind, "insertText");
  assert.equal(shortSeq[shortSeq.length - 1].text, "🚀");

  const longText = "The quick brown fox jumps over the lazy dog. ".repeat(4);
  const capped = H.planTypingSequence(longText, { rng, maxDurationMs: 3200 });
  const totalMs = capped.reduce((a, s) => a + s.holdMs + s.afterMs, 0);
  assert.ok(totalMs <= 3200, `exceeded maxDurationMs: ${totalMs}`);
  assert.equal(capped.map((s) => (s.kind === "key" ? s.key : s.text)).join(""), longText);

  const hugeText = "a".repeat(800);
  const hugeCapped = H.planTypingSequence(hugeText, { rng, maxDurationMs: 3200 });
  const hugeMs = hugeCapped.reduce((a, s) => a + s.holdMs + s.afterMs, 0);
  assert.ok(hugeMs <= 3200, `huge exceeded maxDurationMs: ${hugeMs}`);
  assert.equal(hugeCapped.map((s) => s.text).join(""), hugeText);
});
