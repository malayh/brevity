(() => {
  const THEME_KEY = "brv-theme";
  const params = new URLSearchParams(location.search);

  const readTheme = () => {
    const forced = params.get("theme");
    if (forced === "light" || forced === "dark") return forced;
    try {
      return localStorage.getItem(THEME_KEY) || "dark";
    } catch {
      return "dark";
    }
  };

  const applyTheme = (theme) => {
    const val = theme === "light" ? "light" : "dark";
    document.documentElement.dataset.theme = val;
    try {
      localStorage.setItem(THEME_KEY, val);
    } catch {}
    document.querySelectorAll("[data-theme-set]").forEach((btn) => {
      btn.setAttribute("aria-checked", String(btn.dataset.themeSet === val));
    });
  };

  applyTheme(readTheme());

  const refreshIcons = () => {
    if (window.lucide && typeof window.lucide.createIcons === "function") {
      window.lucide.createIcons();
    }
  };

  const showToast = (msg, tone = "ok") => {
    let stack = document.querySelector(".toast-stack");
    if (!stack) {
      stack = document.createElement("div");
      stack.className = "toast-stack";
      document.body.appendChild(stack);
    }
    const el = document.createElement("div");
    el.className = "toast";
    const color =
      tone === "error"
        ? "var(--color-error)"
        : tone === "warn"
          ? "var(--color-warn)"
          : "var(--color-brand-fg)";
    el.innerHTML = `<span class="badge__dot" style="background:${color}"></span><span>${escapeHtml(msg)}</span>`;
    stack.appendChild(el);
    setTimeout(() => el.remove(), 3000);
  };

  const escapeHtml = (s) =>
    String(s ?? "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");

  const getState = (fallback) => params.get("state") || fallback;

  const closeMenus = () => {
    document.querySelectorAll(".menu-popover.is-open").forEach((m) => m.classList.remove("is-open"));
  };

  const bindShell = () => {
    document.addEventListener("click", (e) => {
      const themeBtn = e.target.closest("[data-theme-set]");
      if (themeBtn) {
        applyTheme(themeBtn.dataset.themeSet);
        closeMenus();
        return;
      }

      const menuTrigger = e.target.closest("[data-menu]");
      if (menuTrigger) {
        e.stopPropagation();
        const target = document.getElementById(menuTrigger.dataset.menu);
        if (!target) return;
        const wasOpen = target.classList.contains("is-open");
        closeMenus();
        if (!wasOpen) {
          const rect = menuTrigger.getBoundingClientRect();
          target.style.top = `${Math.min(rect.bottom + 6, window.innerHeight - 180)}px`;
          target.style.left = `${Math.min(rect.left, window.innerWidth - 220)}px`;
          target.classList.add("is-open");
        }
        return;
      }

      if (!e.target.closest(".menu-popover")) {
        closeMenus();
      }

      if (e.target.closest("[data-nav-open]")) {
        document.getElementById("sidebar")?.classList.add("is-open");
        document.getElementById("scrim")?.classList.add("is-open");
        return;
      }

      if (e.target.closest("#scrim")) {
        document.getElementById("sidebar")?.classList.remove("is-open");
        document.getElementById("scrim")?.classList.remove("is-open");
      }
    });

    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape") {
        closeMenus();
        document.getElementById("sidebar")?.classList.remove("is-open");
        document.getElementById("scrim")?.classList.remove("is-open");
      }
    });
  };

  const renderSidebar = (activeSurface) => {
    const host = document.getElementById("sidebar");
    if (!host) return;
    host.innerHTML = `
      <div class="sidebar__head">
        <div class="sidebar__brand">
          <a class="sidebar__logo" href="index.html" aria-label="Brevity mock hub">
            <img class="logo-dark" src="assets/brevity-logo-on-dark.svg" alt="Brevity">
            <img class="logo-light" src="assets/brevity-logo-on-light.svg" alt="Brevity">
          </a>
          <a class="btn btn--ghost btn--xs" href="index.html" title="Mock hub"><i data-lucide="layout-grid"></i>Hub</a>
        </div>
        <div class="switcher-row">
          <button type="button" class="switcher-btn" data-menu="tenant-menu" title="Switch tenant">
            <span class="switcher-btn__mark">A</span>
            <span class="switcher-btn__label">acme</span>
            <i data-lucide="chevrons-up-down"></i>
          </button>
          <button type="button" class="switcher-btn" data-menu="app-menu" title="Switch app">
            <i data-lucide="box" style="color:var(--color-brand-fg)"></i>
            <span class="switcher-btn__label">crm</span>
            <i data-lucide="chevrons-up-down"></i>
          </button>
        </div>
      </div>
      <div class="sidebar__nav">
        <div class="nav-group">
          <span class="nav-group__label">Storage surfaces</span>
          <a class="nav-item" href="files.html" ${activeSurface === "files" ? 'aria-current="page"' : ""}>
            <i data-lucide="folder-tree"></i><span class="nav-item__label">Files</span><span class="nav-item__count">8</span>
          </a>
          <a class="nav-item" href="blobs.html" ${activeSurface === "blobs" ? 'aria-current="page"' : ""}>
            <i data-lucide="archive"></i><span class="nav-item__label">Blobs</span><span class="nav-item__count">2</span>
          </a>
          <a class="nav-item" href="db.html" ${activeSurface === "db" ? 'aria-current="page"' : ""}>
            <i data-lucide="database"></i><span class="nav-item__label">Database</span><span class="nav-item__count">2</span>
          </a>
        </div>
        <div class="nav-group">
          <span class="nav-group__label">CRM shortcuts</span>
          <a class="nav-item" href="db.html?state=kanban">
            <i data-lucide="kanban"></i><span class="nav-item__label">Deal board</span>
          </a>
          <a class="nav-item" href="db.html?state=sql">
            <i data-lucide="terminal"></i><span class="nav-item__label">SQL Console</span>
          </a>
          <a class="nav-item" href="db.html?state=erd">
            <i data-lucide="network"></i><span class="nav-item__label">Schema ERD</span>
          </a>
        </div>
      </div>
      <div class="sidebar__foot">
        <div class="segmented" role="group" aria-label="Theme" style="width:100%">
          <button type="button" class="segmented__item" data-theme-set="dark" style="flex:1;justify-content:center"><i data-lucide="moon"></i>Dark</button>
          <button type="button" class="segmented__item" data-theme-set="light" style="flex:1;justify-content:center"><i data-lucide="sun"></i>Light</button>
        </div>
        <button type="button" class="user-btn" data-menu="user-menu">
          <span class="avatar">PN</span>
          <span class="user-btn__meta">
            <span class="user-btn__name">Priya Nair</span>
            <span class="user-btn__email">priya@acme.dev · owner</span>
          </span>
          <i data-lucide="chevrons-up-down" style="width:14px;height:14px;color:var(--color-fg-muted)"></i>
        </button>
      </div>
      <div class="menu-popover" id="tenant-menu">
        <div class="menu-popover__label">Tenants</div>
        <button type="button" class="menu-popover__item" data-toast-pick="Tenant: acme"><span>acme</span><span class="badge badge--brand">active</span></button>
        <button type="button" class="menu-popover__item" data-toast-pick="Switched tenant to northwind (mock)"><span>northwind</span><span class="muted">member</span></button>
      </div>
      <div class="menu-popover" id="app-menu">
        <div class="menu-popover__label">Apps in acme</div>
        <button type="button" class="menu-popover__item" data-toast-pick="App: crm (schema v3)"><span>crm</span><span class="badge badge--brand">v3</span></button>
        <button type="button" class="menu-popover__item" data-toast-pick="Switched app to ops (mock)"><span>ops</span><span class="muted">v2</span></button>
      </div>
      <div class="menu-popover" id="user-menu">
        <div class="menu-popover__label">Tenant account</div>
        <a class="menu-popover__item" href="index.html"><span>Mock hub</span></a>
        <div class="menu-popover__sep"></div>
        <a class="menu-popover__item" href="login.html"><span>Sign out</span></a>
      </div>
    `;
    host.querySelectorAll("[data-toast-pick]").forEach((btn) => {
      btn.addEventListener("click", () => {
        showToast(btn.dataset.toastPick);
        closeMenus();
      });
    });
    applyTheme(document.documentElement.dataset.theme || "dark");
    refreshIcons();
  };

  window.BrevityMock = {
    applyTheme,
    refreshIcons,
    showToast,
    escapeHtml,
    getState,
    renderSidebar,
  };

  document.addEventListener("DOMContentLoaded", () => {
    bindShell();
    applyTheme(document.documentElement.dataset.theme || "dark");
    refreshIcons();
  });
})();
