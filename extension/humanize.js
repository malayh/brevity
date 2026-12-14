(function (root) {
  const NAMED_KEYS = {
    Enter: [13, "Enter", "\r"],
    Tab: [9, "Tab", "\t"],
    Backspace: [8, "Backspace", ""],
    Escape: [27, "Escape", ""],
    Delete: [46, "Delete", ""],
    " ": [32, "Space", " "],
    ArrowLeft: [37, "ArrowLeft", ""],
    ArrowUp: [38, "ArrowUp", ""],
    ArrowRight: [39, "ArrowRight", ""],
    ArrowDown: [40, "ArrowDown", ""],
    Home: [36, "Home", ""],
    End: [35, "End", ""],
    PageUp: [33, "PageUp", ""],
    PageDown: [34, "PageDown", ""],
  };

  const PUNCT_KEYS = {
    "`": ["Backquote", 192],
    "-": ["Minus", 189],
    "=": ["Equal", 187],
    "[": ["BracketLeft", 219],
    "]": ["BracketRight", 221],
    "\\": ["Backslash", 220],
    ";": ["Semicolon", 186],
    "'": ["Quote", 222],
    ",": ["Comma", 188],
    ".": ["Period", 190],
    "/": ["Slash", 191],
  };

  const SHIFTED_CHARS = {
    "~": "`",
    "!": "1",
    "@": "2",
    "#": "3",
    "$": "4",
    "%": "5",
    "^": "6",
    "&": "7",
    "*": "8",
    "(": "9",
    ")": "0",
    "_": "-",
    "+": "=",
    "{": "[",
    "}": "]",
    "|": "\\",
    ":": ";",
    '"': "'",
    "<": ",",
    ">": ".",
    "?": "/",
  };

  const PAUSE_CHARS = new Set([" ", ".", ",", "!", "?", ";", ":", "\n"]);

  function clamp(v, lo, hi) {
    return Math.min(hi, Math.max(lo, v));
  }

  function randRange(lo, hi, rng) {
    const r = rng ? rng() : Math.random();
    return lo + r * (hi - lo);
  }

  function randNormal(rng) {
    const fn = rng || Math.random;
    const u1 = Math.max(1e-7, fn());
    const u2 = fn();
    const z = Math.sqrt(-2 * Math.log(u1)) * Math.cos(2 * Math.PI * u2);
    return clamp(z, -2.5, 2.5);
  }

  function cubicBezier(p0, p1, p2, p3, t) {
    const mt = 1 - t;
    return mt * mt * mt * p0 + 3 * mt * mt * t * p1 + 3 * mt * t * t * p2 + t * t * t * p3;
  }

  function easeInOutCubic(t) {
    return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
  }

  function planMousePath(from, to, opts) {
    const rng = (opts && opts.rng) || Math.random;
    const fx = Number(from && from.x) || 0;
    const fy = Number(from && from.y) || 0;
    const tx = Number(to && to.x) || 0;
    const ty = Number(to && to.y) || 0;
    const dx = tx - fx;
    const dy = ty - fy;
    const dist = Math.hypot(dx, dy);

    if (dist <= 8) {
      return [{ x: Math.round(tx), y: Math.round(ty), delayMs: 12 }];
    }

    const durationMs = clamp(120 + 65 * Math.log2(dist / 10 + 1), 140, 520);
    const steps = clamp(Math.round(durationMs / 16), 8, 34);
    const ux = dx / dist;
    const uy = dy / dist;
    const nx = -uy;
    const ny = ux;
    const side = rng() < 0.5 ? -1 : 1;

    const overshoot = dist > 220 && rng() < 0.25;
    const overLen = overshoot ? randRange(4, 12, rng) : 0;
    const endX = tx + ux * overLen;
    const endY = ty + uy * overLen;
    const edx = endX - fx;
    const edy = endY - fy;

    const off1 = dist * randRange(0.08, 0.22, rng) * side;
    const off2 = dist * randRange(0.05, 0.16, rng) * side;
    const t1 = randRange(0.22, 0.38, rng);
    const t2 = randRange(0.62, 0.80, rng);
    const c1x = fx + edx * t1 + nx * off1;
    const c1y = fy + edy * t1 + ny * off1;
    const c2x = fx + edx * t2 + nx * off2;
    const c2y = fy + edy * t2 + ny * off2;

    const points = [];
    const baseDelay = durationMs / steps;
    for (let i = 1; i <= steps; i++) {
      const linear = i / steps;
      const u = easeInOutCubic(linear);
      let x = cubicBezier(fx, c1x, c2x, endX, u);
      let y = cubicBezier(fy, c1y, c2y, endY, u);
      const isLastMain = i === steps;
      if (!isLastMain) {
        const env = Math.sin(Math.PI * linear);
        const jitter = randRange(-1.4, 1.4, rng) * env;
        x += nx * jitter;
        y += ny * jitter;
      }
      const delayMs = Math.round(clamp(baseDelay * randRange(0.75, 1.25, rng), 10, 22));
      points.push({ x: Math.round(x), y: Math.round(y), delayMs });
    }

    if (overshoot) {
      const settleCount = rng() < 0.5 ? 2 : 3;
      const startSettle = points[points.length - 1];
      for (let j = 1; j <= settleCount; j++) {
        const frac = j / settleCount;
        const sx = j === settleCount ? tx : startSettle.x + (tx - startSettle.x) * frac;
        const sy = j === settleCount ? ty : startSettle.y + (ty - startSettle.y) * frac;
        points.push({
          x: Math.round(sx),
          y: Math.round(sy),
          delayMs: Math.round(randRange(14, 24, rng)),
        });
      }
    }

    points[points.length - 1].x = Math.round(tx);
    points[points.length - 1].y = Math.round(ty);
    return points;
  }

  function pickClickPoint(rect, opts) {
    const rng = (opts && opts.rng) || Math.random;
    const x = Number(rect && rect.x) || 0;
    const y = Number(rect && rect.y) || 0;
    const w = Math.max(1, Number(rect && rect.w) || 1);
    const h = Math.max(1, Number(rect && rect.h) || 1);
    const ox = clamp(randNormal(rng) * 0.16, -0.30, 0.30);
    const oy = clamp(randNormal(rng) * 0.16, -0.30, 0.30);
    return {
      x: Math.round(x + w * (0.5 + ox)),
      y: Math.round(y + h * (0.5 + oy)),
    };
  }

  function distributeAxis(total, weights) {
    if (total === 0) {
      return weights.map(() => 0);
    }
    const weightSum = weights.reduce((a, b) => a + b, 0) || 1;
    const out = weights.map((w) => Math.round((total * w) / weightSum));
    const diff = total - out.reduce((a, b) => a + b, 0);
    out[0] += diff;
    return out;
  }

  function planScrollTicks(dx, dy, opts) {
    const rng = (opts && opts.rng) || Math.random;
    const totalX = Math.round(Number(dx) || 0);
    const totalY = Math.round(Number(dy) || 0);
    if (totalX === 0 && totalY === 0) {
      return [];
    }
    const mag = Math.max(Math.abs(totalX), Math.abs(totalY));
    const count = clamp(Math.round(mag / 75), 5, 14);
    const weights = [];
    for (let i = 0; i < count; i++) {
      const decay = Math.pow(1 - i / (count + 0.5), 1.35);
      weights.push(decay * randRange(0.88, 1.12, rng));
    }
    const dxs = distributeAxis(totalX, weights);
    const dys = distributeAxis(totalY, weights);
    const ticks = [];
    for (let i = 0; i < count; i++) {
      ticks.push({
        dx: dxs[i],
        dy: dys[i],
        delayMs: Math.round(randRange(25, 65, rng)),
      });
    }
    return ticks;
  }

  function resolveKeySpec(key, extraModifiers) {
    let modifiers = Number(extraModifiers) || 0;
    if (key === "\n") {
      return { key: "Enter", code: "Enter", vk: 13, modifiers, text: "\r", printable: false };
    }
    if (key === "\t") {
      return { key: "Tab", code: "Tab", vk: 9, modifiers, text: "\t", printable: false };
    }
    if (Object.prototype.hasOwnProperty.call(NAMED_KEYS, key)) {
      const [vk, code, text] = NAMED_KEYS[key];
      const isSpace = key === " ";
      return { key, code, vk, modifiers, text, printable: isSpace && !(modifiers & 7) };
    }
    if (typeof key !== "string" || key.length === 0) {
      return null;
    }
    if (key.length > 1) {
      if (/^[A-Za-z][A-Za-z0-9]+$/.test(key)) {
        return { key, code: key, vk: 0, modifiers, text: "", printable: false };
      }
      return null;
    }
    const codePoint = key.charCodeAt(0);
    if (codePoint < 32 || codePoint > 126) {
      return null;
    }
    const unshifted = Object.prototype.hasOwnProperty.call(SHIFTED_CHARS, key) ? SHIFTED_CHARS[key] : key;
    const needsShift = Object.prototype.hasOwnProperty.call(SHIFTED_CHARS, key) || (key >= "A" && key <= "Z");
    if (needsShift && !(modifiers & 7)) {
      modifiers |= 8;
    }
    let code = "";
    let vk = 0;
    if (unshifted >= "a" && unshifted <= "z") {
      const up = unshifted.toUpperCase();
      code = `Key${up}`;
      vk = up.charCodeAt(0);
    } else if (unshifted >= "A" && unshifted <= "Z") {
      code = `Key${unshifted}`;
      vk = unshifted.charCodeAt(0);
    } else if (unshifted >= "0" && unshifted <= "9") {
      code = `Digit${unshifted}`;
      vk = unshifted.charCodeAt(0);
    } else if (Object.prototype.hasOwnProperty.call(PUNCT_KEYS, unshifted)) {
      const entry = PUNCT_KEYS[unshifted];
      code = entry[0];
      vk = entry[1];
    } else {
      return null;
    }
    return {
      key,
      code,
      vk,
      modifiers,
      text: key,
      printable: !(modifiers & 7),
    };
  }

  function planTypingSequence(text, opts) {
    const rng = (opts && opts.rng) || Math.random;
    const maxDurationMs = opts && typeof opts.maxDurationMs === "number" ? opts.maxDurationMs : 0;
    const chars = Array.from(String(text || ""));
    if (chars.length === 0) {
      return [];
    }

    const steps = [];
    for (let i = 0; i < chars.length; i++) {
      const ch = chars[i];
      const spec = resolveKeySpec(ch, 0);
      const baseAfter = clamp(Math.round(85 + randNormal(rng) * 24), 45, 135);
      const afterMs = PAUSE_CHARS.has(ch) ? Math.round(randRange(110, 260, rng)) : baseAfter;
      if (spec) {
        steps.push({
          kind: "key",
          key: spec.key,
          code: spec.code,
          vk: spec.vk,
          modifiers: spec.modifiers,
          text: spec.text,
          printable: spec.printable,
          holdMs: Math.round(randRange(20, 55, rng)),
          afterMs,
        });
      } else {
        steps.push({
          kind: "insertText",
          text: ch,
          holdMs: 0,
          afterMs,
        });
      }
    }

    if (maxDurationMs > 0) {
      const total = steps.reduce((acc, s) => acc + s.holdMs + s.afterMs, 0);
      if (total > maxDurationMs) {
        const minPerStep = 8;
        if (steps.length * minPerStep <= maxDurationMs) {
          const scale = maxDurationMs / total;
          for (const s of steps) {
            if (s.holdMs > 0) {
              s.holdMs = Math.max(4, Math.floor(s.holdMs * scale));
            }
            s.afterMs = Math.max(4, Math.floor(s.afterMs * scale));
          }
        } else {
          const maxSteps = Math.max(1, Math.floor(maxDurationMs / 16));
          const chunkSize = Math.ceil(chars.length / maxSteps);
          const batched = [];
          for (let i = 0; i < chars.length; i += chunkSize) {
            batched.push({
              kind: "insertText",
              text: chars.slice(i, i + chunkSize).join(""),
              holdMs: 0,
              afterMs: Math.max(4, Math.floor(maxDurationMs / maxSteps)),
            });
          }
          return batched;
        }
      }
    }

    return steps;
  }

  const api = {
    clamp,
    randRange,
    randNormal,
    planMousePath,
    pickClickPoint,
    planScrollTicks,
    resolveKeySpec,
    planTypingSequence,
  };

  root.BrevityHumanize = api;
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : self);
