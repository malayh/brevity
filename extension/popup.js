const statusPill = document.getElementById("status-pill");
const browserMeta = document.getElementById("browser-meta");
const pauseToggle = document.getElementById("pause-toggle");
const humanizeToggle = document.getElementById("humanize-toggle");
const dedicatedWindowToggle = document.getElementById("dedicated-window-toggle");
const showCursorToggle = document.getElementById("show-cursor-toggle");
const cursorRow = document.getElementById("cursor-row");
const labelInput = document.getElementById("label-input");
const saveLabelBtn = document.getElementById("save-label");
const defaultToggle = document.getElementById("default-toggle");
const tabCount = document.getElementById("tab-count");
const detachAllBtn = document.getElementById("detach-all");
const tabsList = document.getElementById("tabs-list");
const instanceIdEl = document.getElementById("instance-id");
const reconnectBtn = document.getElementById("reconnect-btn");

function send(msg) {
  return new Promise((resolve) => chrome.runtime.sendMessage(msg, resolve));
}

function render(st) {
  if (!st) {
    return;
  }
  statusPill.className = "pill";
  if (st.paused) {
    statusPill.classList.add("pill-paused");
    statusPill.textContent = "Paused";
  } else if (st.daemonConnected) {
    statusPill.classList.add("pill-ok");
    statusPill.textContent = st.machineSlug ? `Connected (${st.machineSlug})` : "Connected";
  } else {
    statusPill.classList.add("pill-off");
    statusPill.textContent = "Daemon offline";
  }

  const labelText = st.assignedLabel && st.assignedLabel !== st.label ? `${st.label} -> ${st.assignedLabel}` : st.label;
  browserMeta.textContent = st.lastError && !st.daemonConnected
    ? `${st.browserName || "Chromium"} · ${st.lastError}`
    : `${st.browserName || "Chromium"} · ${labelText || ""}`;
  pauseToggle.checked = Boolean(st.paused);
  humanizeToggle.checked = st.humanize !== false;
  dedicatedWindowToggle.checked = st.dedicatedWindow !== false;
  showCursorToggle.checked = st.showCursor !== false;
  showCursorToggle.disabled = !humanizeToggle.checked;
  cursorRow.classList.toggle("disabled", !humanizeToggle.checked);
  if (document.activeElement !== labelInput) {
    labelInput.value = st.label || "";
  }
  defaultToggle.checked = Boolean(st.isDefault);
  instanceIdEl.textContent = `id: ${st.instanceId || ""}`;

  const tabs = Array.isArray(st.attachedTabs) ? st.attachedTabs : [];
  tabCount.textContent = String(tabs.length);
  detachAllBtn.hidden = tabs.length === 0;
  tabsList.textContent = "";
  if (tabs.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = "No attached tabs";
    tabsList.appendChild(empty);
    return;
  }
  for (const tab of tabs) {
    const row = document.createElement("div");
    row.className = "tab-item";
    const info = document.createElement("div");
    info.className = "tab-info";
    const title = document.createElement("div");
    title.className = "tab-title";
    title.textContent = tab.title || "(untitled)";
    const url = document.createElement("div");
    url.className = "tab-url";
    url.textContent = tab.url || "";
    info.appendChild(title);
    info.appendChild(url);
    const btn = document.createElement("button");
    btn.className = "btn-link";
    btn.textContent = "Detach";
    btn.addEventListener("click", async () => {
      await send({ type: "detach_tab", tabId: tab.tabId });
      await refresh();
    });
    row.appendChild(info);
    row.appendChild(btn);
    tabsList.appendChild(row);
  }
}

async function refresh() {
  const st = await send({ type: "get_status" });
  render(st);
}

pauseToggle.addEventListener("change", async () => {
  await send({ type: "set_paused", paused: pauseToggle.checked });
  await refresh();
});

async function saveHumanizeSettings() {
  await send({
    type: "set_settings",
    humanize: humanizeToggle.checked,
    dedicatedWindow: dedicatedWindowToggle.checked,
    showCursor: showCursorToggle.checked,
  });
  await refresh();
}

humanizeToggle.addEventListener("change", () => void saveHumanizeSettings());
dedicatedWindowToggle.addEventListener("change", () => void saveHumanizeSettings());
showCursorToggle.addEventListener("change", () => void saveHumanizeSettings());

saveLabelBtn.addEventListener("click", async () => {
  await send({ type: "set_label", label: labelInput.value });
  await refresh();
});

labelInput.addEventListener("keydown", async (ev) => {
  if (ev.key === "Enter") {
    await send({ type: "set_label", label: labelInput.value });
    await refresh();
  }
});

defaultToggle.addEventListener("change", async () => {
  await send({ type: "set_default", isDefault: defaultToggle.checked });
  await refresh();
});

detachAllBtn.addEventListener("click", async () => {
  await send({ type: "detach_all" });
  await refresh();
});

reconnectBtn.addEventListener("click", async () => {
  await send({ type: "reconnect" });
  setTimeout(() => void refresh(), 250);
});

void refresh();
