import { createServer } from "node:http";
import { createReadStream, existsSync, statSync } from "node:fs";
import { extname, join, normalize } from "node:path";

const PORT = Number(process.env.PORT || 6623);
const HOST = process.env.HOST || "0.0.0.0";
const DIST_DIR = join(process.cwd(), "dist");
const API_BASE_URL = process.env.BREVITY_API_URL || "http://localhost:8080";
const GRPC_BASE_URL = process.env.BREVITY_GRPC_URL || "";

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".json": "application/json; charset=utf-8",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".wasm": "application/wasm",
};

const sendFile = (res, filePath, cacheHeader) => {
  const mime = MIME[extname(filePath).toLowerCase()] || "application/octet-stream";
  res.writeHead(200, {
    "Content-Type": mime,
    "Cache-Control": cacheHeader,
  });
  createReadStream(filePath).pipe(res);
};

createServer((req, res) => {
  const rawUrl = req.url || "/";
  const pathname = decodeURIComponent(rawUrl.split("?")[0]);

  if (pathname === "/config.js") {
    const body = `window.__BREVITY_CONFIG__ = ${JSON.stringify({ apiBaseUrl: API_BASE_URL, grpcUrl: GRPC_BASE_URL })};`;
    res.writeHead(200, {
      "Content-Type": "text/javascript; charset=utf-8",
      "Cache-Control": "no-store",
    });
    res.end(body);
    return;
  }

  if (pathname === "/healthz") {
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end('{"ui":"ok"}');
    return;
  }

  const safePath = normalize(pathname).replace(/^(\.\.(\/|\\|$))+/, "");
  const candidate = join(DIST_DIR, safePath);
  if (safePath !== "/" && existsSync(candidate) && statSync(candidate).isFile()) {
    const cache = pathname.startsWith("/assets/")
      ? "public, max-age=31536000, immutable"
      : "no-cache";
    sendFile(res, candidate, cache);
    return;
  }

  const indexHtml = join(DIST_DIR, "index.html");
  if (existsSync(indexHtml)) {
    sendFile(res, indexHtml, "no-cache");
    return;
  }

  res.writeHead(404, { "Content-Type": "text/plain" });
  res.end("Not found");
}).listen(PORT, HOST, () => {
  console.log(`brevity-ui listening on http://${HOST}:${PORT}`);
});
