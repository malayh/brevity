import { useEffect, useRef } from "react";
import Editor, { DiffEditor, loader, type OnMount } from "@monaco-editor/react";
import * as monaco from "monaco-editor";
import editorWorker from "monaco-editor/editor/editor.worker?worker";
import jsonWorker from "monaco-editor/language/json/json.worker?worker";
import cssWorker from "monaco-editor/language/css/css.worker?worker";
import htmlWorker from "monaco-editor/language/html/html.worker?worker";
import tsWorker from "monaco-editor/language/typescript/ts.worker?worker";
import { useTheme } from "../lib/theme";
import { useIsDesktop } from "../lib/useMediaQuery";

let monacoConfigured = false;

function ensureMonaco() {
  if (monacoConfigured) return;
  monacoConfigured = true;
  (self as unknown as { MonacoEnvironment?: { getWorker: (_id: string, label: string) => Worker } }).MonacoEnvironment = {
    getWorker(_id: string, label: string) {
      if (label === "json") return new jsonWorker();
      if (label === "css" || label === "scss" || label === "less") return new cssWorker();
      if (label === "html" || label === "handlebars" || label === "razor") return new htmlWorker();
      if (label === "typescript" || label === "javascript") return new tsWorker();
      return new editorWorker();
    },
  };
  loader.config({ monaco });
}

export interface MonacoCodeEditorProps {
  value: string;
  language: string;
  readOnly?: boolean;
  wordWrap?: boolean;
  minimap?: boolean;
  onChange?: (val: string) => void;
  onSave?: () => void;
  onRun?: () => void;
  height?: string;
}

export function MonacoCodeEditor({
  value,
  language,
  readOnly = false,
  wordWrap = false,
  minimap = false,
  onChange,
  onSave,
  onRun,
  height = "100%",
}: MonacoCodeEditorProps) {
  ensureMonaco();
  const { theme } = useTheme();
  const saveRef = useRef(onSave);
  const runRef = useRef(onRun);
  useEffect(() => {
    saveRef.current = onSave;
    runRef.current = onRun;
  }, [onSave, onRun]);

  const handleMount: OnMount = (editor, monacoInstance) => {
    editor.addCommand(monacoInstance.KeyMod.CtrlCmd | monacoInstance.KeyCode.KeyS, () => {
      saveRef.current?.();
    });
    editor.addCommand(monacoInstance.KeyMod.CtrlCmd | monacoInstance.KeyCode.Enter, () => {
      runRef.current?.();
    });
  };

  return (
    <Editor
      height={height}
      language={language}
      value={value}
      theme={theme === "light" ? "vs" : "vs-dark"}
      onMount={handleMount}
      onChange={(next) => onChange?.(next ?? "")}
      options={{
        readOnly,
        wordWrap: wordWrap ? "on" : "off",
        minimap: { enabled: minimap },
        fontFamily: '"Geist Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
        fontSize: 12.5,
        lineHeight: 20,
        scrollBeyondLastLine: false,
        automaticLayout: true,
        padding: { top: 10, bottom: 10 },
        renderWhitespace: "selection",
        tabSize: 2,
      }}
    />
  );
}

export function MonacoDiffViewer({
  original,
  modified,
  language,
  height = "100%",
}: {
  original: string;
  modified: string;
  language: string;
  height?: string;
}) {
  ensureMonaco();
  const { theme } = useTheme();
  const isDesktop = useIsDesktop();
  return (
    <DiffEditor
      height={height}
      language={language}
      original={original}
      modified={modified}
      theme={theme === "light" ? "vs" : "vs-dark"}
      options={{
        readOnly: true,
        renderSideBySide: isDesktop,
        automaticLayout: true,
        fontFamily: '"Geist Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
        fontSize: 12,
        minimap: { enabled: false },
      }}
    />
  );
}
