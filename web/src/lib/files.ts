export type FilePreviewKind = "image" | "video" | "audio" | "pdf" | "text" | "binary";

export const MAX_TEXT_PREVIEW_BYTES = 2 * 1024 * 1024;

const IMAGE_EXTS = new Set(["png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "ico", "bmp"]);
const VIDEO_EXTS = new Set(["mp4", "webm", "mov", "ogv"]);
const AUDIO_EXTS = new Set(["mp3", "wav", "ogg", "flac", "m4a", "aac"]);
const TEXT_EXTS = new Set([
  "txt", "md", "markdown", "json", "toml", "brevity", "yaml", "yml", "xml", "csv", "tsv",
  "sql", "py", "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "html", "htm", "css", "scss",
  "sh", "bash", "zsh", "go", "java", "c", "h", "cpp", "hpp", "rb", "php", "env", "ini",
  "cfg", "conf", "log", "gitignore", "dockerfile", "makefile",
]);

export function extOf(name: string): string {
  const base = name.split("/").pop() || name;
  const lower = base.toLowerCase();
  if (lower === "dockerfile" || lower === "makefile") return lower;
  const idx = lower.lastIndexOf(".");
  return idx >= 0 ? lower.slice(idx + 1) : "";
}

export function classifyFile(name: string, mime?: string | null): FilePreviewKind {
  const ext = extOf(name);
  if (IMAGE_EXTS.has(ext) || mime?.startsWith("image/")) return "image";
  if (VIDEO_EXTS.has(ext) || mime?.startsWith("video/")) return "video";
  if (AUDIO_EXTS.has(ext) || mime?.startsWith("audio/")) return "audio";
  if (ext === "pdf" || mime === "application/pdf") return "pdf";
  if (
    TEXT_EXTS.has(ext) ||
    mime?.startsWith("text/") ||
    mime === "application/json" ||
    mime === "application/toml" ||
    mime === "application/xml"
  ) {
    return "text";
  }
  return "binary";
}

export function monacoLanguage(name: string): string {
  const ext = extOf(name);
  const map: Record<string, string> = {
    ts: "typescript",
    tsx: "typescript",
    js: "javascript",
    jsx: "javascript",
    mjs: "javascript",
    cjs: "javascript",
    json: "json",
    html: "html",
    htm: "html",
    css: "css",
    scss: "scss",
    sql: "sql",
    md: "markdown",
    markdown: "markdown",
    py: "python",
    rs: "rust",
    go: "go",
    sh: "shell",
    bash: "shell",
    yaml: "yaml",
    yml: "yaml",
    xml: "xml",
    toml: "ini",
    brevity: "ini",
    ini: "ini",
    dockerfile: "dockerfile",
    csv: "plaintext",
    txt: "plaintext",
    log: "plaintext",
  };
  return map[ext] || "plaintext";
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatEpoch(sec: number): string {
  if (!sec) return "—";
  const d = new Date(sec * 1000);
  const diff = Math.floor((Date.now() - d.getTime()) / 1000);
  if (diff >= 0 && diff < 60) return "just now";
  if (diff >= 60 && diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff >= 3600 && diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return d.toISOString().slice(0, 16).replace("T", " ");
}
