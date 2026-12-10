document.addEventListener("DOMContentLoaded", () => {
  const { renderSidebar, refreshIcons, showToast, escapeHtml, getState } = window.BrevityMock;
  renderSidebar("db");

  const stateParam = getState("grid");
  const contacts = structuredClone(window.BREVITY_STORY.contacts);
  const deals = structuredClone(window.BREVITY_STORY.deals);
  const savedViews = structuredClone(window.BREVITY_STORY.savedViews);
  const savedQueries = structuredClone(window.BREVITY_STORY.savedQueries);
  const stages = window.BREVITY_STORY.stages;
  const migrations = window.BREVITY_STORY.migrations;

  let activeTable = "deals";
  let activeViewId = savedViews[0].id;
  let mode = "grid";
  let grouped = false;
  let filterOpen = false;
  let filterApplied = false;
  let searchText = "";
  let sortCol = "amount_usd";
  let sortDir = "desc";
  let selectedIds = new Set();
  let editingCell = null;
  let drawerDealId = null;
  let activeQueryId = savedQueries[0].id;
  let sqlDraft = savedQueries[0].sql;
  let sqlSearch = "";
  let sqlScope = "crm";
  let sqlTab = "results";
  let sqlParam1 = "20000";
  let forceEmpty = false;
  let openModalOnLoad = null;

  if (stateParam === "grid-grouped") {
    mode = "grid";
    grouped = true;
    activeViewId = "v-grouped";
  } else if (stateParam === "grid-filter") {
    mode = "grid";
    filterOpen = true;
    filterApplied = true;
  } else if (stateParam === "list") {
    mode = "list";
    activeViewId = "v-list";
  } else if (stateParam === "kanban") {
    mode = "kanban";
    activeViewId = "v-kanban";
  } else if (stateParam === "gallery") {
    mode = "gallery";
    activeViewId = "v-gallery";
  } else if (stateParam === "calendar") {
    mode = "calendar";
    activeViewId = "v-calendar";
  } else if (stateParam === "form") {
    mode = "form";
    activeViewId = "v-form";
  } else if (stateParam === "record-drawer") {
    mode = "grid";
    drawerDealId = "d-101";
  } else if (stateParam === "create-view") {
    mode = "grid";
    openModalOnLoad = "create";
  } else if (stateParam === "view-settings") {
    mode = "kanban";
    activeViewId = "v-kanban";
    openModalOnLoad = "settings";
  } else if (stateParam === "sql") {
    mode = "sql";
  } else if (stateParam === "erd") {
    mode = "erd";
  } else if (stateParam === "empty") {
    mode = "grid";
    forceEmpty = true;
    searchText = "nonexistent-corp";
  }

  const contactById = (id) => contacts.find((c) => c.id === id);
  const usd = (n) => `$${Number(n || 0).toLocaleString("en-US")}`;
  const stageTone = (s) => {
    if (s === "won") return "badge--ok";
    if (s === "negotiation") return "badge--brand";
    if (s === "proposal") return "badge--info";
    if (s === "qualified") return "badge--warn";
    if (s === "lost") return "badge--error";
    return "badge--purple";
  };

  const filteredDeals = () => {
    if (forceEmpty) return [];
    let rows = [...deals];
    if (filterApplied) {
      rows = rows.filter((d) => d.amount_usd >= 20000 && (d.stage === "proposal" || d.stage === "negotiation"));
    }
    const q = searchText.trim().toLowerCase();
    if (q) {
      rows = rows.filter((d) => {
        const c = contactById(d.contact_id);
        return (
          d.title.toLowerCase().includes(q) ||
          d.stage.toLowerCase().includes(q) ||
          (c && (c.full_name.toLowerCase().includes(q) || c.company.toLowerCase().includes(q)))
        );
      });
    }
    rows.sort((a, b) => {
      const av = a[sortCol];
      const bv = b[sortCol];
      const cmp = typeof av === "number" ? av - bv : String(av).localeCompare(String(bv));
      return sortDir === "asc" ? cmp : -cmp;
    });
    return rows;
  };

  const renderHeader = () => {
    const titleEl = document.getElementById("db-title");
    const actionsEl = document.getElementById("db-head-actions");
    if (mode === "sql") {
      titleEl.innerHTML = `<i data-lucide="terminal" style="color:var(--color-brand-fg)"></i>SQL Console`;
      actionsEl.innerHTML = `
        <button type="button" class="btn btn--sm" id="btn-new-q"><i data-lucide="file-plus"></i>New query</button>
        <button type="button" class="btn btn--primary btn--sm" id="btn-save-q"><i data-lucide="bookmark-plus"></i>Save query</button>
      `;
      actionsEl.querySelector("#btn-new-q")?.addEventListener("click", () => {
        activeQueryId = null;
        sqlDraft = "SELECT id, title, stage, amount_usd\nFROM deals\nORDER BY amount_usd DESC\nLIMIT 25;";
        sqlParam1 = "";
        renderAll();
      });
      actionsEl.querySelector("#btn-save-q")?.addEventListener("click", () => {
        const cur = savedQueries.find((x) => x.id === activeQueryId) || null;
        openQueryModal(cur);
      });
      return;
    }
    if (mode === "erd") {
      titleEl.innerHTML = `<i data-lucide="network" style="color:var(--color-brand-fg)"></i>Schema ERD &amp; Migrations`;
      actionsEl.innerHTML = `<button type="button" class="btn btn--sm" id="btn-copy-manifest"><i data-lucide="file-code"></i>View crm.brevity</button>`;
      actionsEl.querySelector("#btn-copy-manifest")?.addEventListener("click", () => (location.href = "files.html?state=editor-code"));
      return;
    }
    titleEl.innerHTML = `<i data-lucide="table-2" style="color:var(--color-brand-fg)"></i>${escapeHtml(activeTable)}`;
    actionsEl.innerHTML = `
      <button type="button" class="btn btn--sm" id="btn-import-csv"><i data-lucide="upload"></i>Import</button>
      <button type="button" class="btn btn--sm" id="btn-export-csv"><i data-lucide="download"></i>Export CSV</button>
      <button type="button" class="btn btn--primary btn--sm" id="btn-add-row"><i data-lucide="plus"></i>Add row</button>
    `;
    actionsEl.querySelector("#btn-export-csv")?.addEventListener("click", () => showToast(`Exported ${filteredDeals().length} rows from ${activeTable} to CSV`));
    actionsEl.querySelector("#btn-import-csv")?.addEventListener("click", () => showToast("Opens CSV/JSON column mapper modal (batch POST)"));
    actionsEl.querySelector("#btn-add-row")?.addEventListener("click", () => {
      mode = "form";
      activeTable = "deals";
      renderAll();
    });
  };

  const renderDbNav = () => {
    const host = document.getElementById("db-nav");
    const viewIcon = (t) =>
      ({ grid: "table-2", list: "list", kanban: "kanban", gallery: "layout-grid", calendar: "calendar", form: "clipboard-list" })[t] || "table-2";
    host.innerHTML = `
      <div class="nav-group__label">Tables</div>
      <button type="button" class="tree-row ${activeTable === "deals" && mode !== "sql" && mode !== "erd" ? "is-active" : ""}" data-pick-table="deals">
        <i data-lucide="table-2"></i><span style="flex:1">deals</span><span class="muted num">${deals.length}</span>
      </button>
      <button type="button" class="tree-row ${activeTable === "contacts" && mode !== "sql" && mode !== "erd" ? "is-active" : ""}" data-pick-table="contacts">
        <i data-lucide="users"></i><span style="flex:1">contacts</span><span class="muted num">${contacts.length}</span>
      </button>

      <div class="nav-group__label" style="margin-top:10px;display:flex;justify-content:space-between;align-items:center">
        <span>Saved views · deals</span>
        <button type="button" class="btn btn--ghost btn--icon btn--xs" id="btn-new-view" title="Create saved view"><i data-lucide="plus"></i></button>
      </div>
      ${savedViews
        .map((v) => {
          const isCur = activeTable === "deals" && v.id === activeViewId && mode !== "sql" && mode !== "erd";
          return `<div style="display:flex;align-items:center;gap:2px">
            <button type="button" class="tree-row ${isCur ? "is-active" : ""}" data-pick-view="${v.id}" style="flex:1;min-width:0">
              <i data-lucide="${viewIcon(v.type)}"></i>
              <span class="truncate" style="flex:1">${escapeHtml(v.name)}</span>
              ${v.visibility === "personal" ? '<i data-lucide="lock" style="width:11px;height:11px" title="Personal view"></i>' : ""}
            </button>
            <button type="button" class="btn btn--ghost btn--icon btn--xs" data-cfg-view="${v.id}" title="Configure view"><i data-lucide="sliders-horizontal"></i></button>
          </div>`;
        })
        .join("")}

      <div class="nav-group__label" style="margin-top:10px">Tools</div>
      <button type="button" class="tree-row ${mode === "sql" ? "is-active" : ""}" data-pick-mode="sql">
        <i data-lucide="terminal"></i><span>SQL Console</span>
      </button>
      <button type="button" class="tree-row ${mode === "erd" ? "is-active" : ""}" data-pick-mode="erd">
        <i data-lucide="network"></i><span>Schema ERD</span>
      </button>
    `;

    host.querySelectorAll("[data-pick-table]").forEach((btn) => {
      btn.addEventListener("click", () => {
        activeTable = btn.dataset.pickTable;
        forceEmpty = false;
        if (mode === "sql" || mode === "erd") mode = "grid";
        if (activeTable === "contacts") mode = "grid";
        renderAll();
      });
    });

    host.querySelectorAll("[data-pick-view]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const v = savedViews.find((x) => x.id === btn.dataset.pickView);
        if (!v) return;
        activeTable = "deals";
        activeViewId = v.id;
        mode = v.type;
        grouped = Boolean(v.grouped);
        forceEmpty = false;
        renderAll();
      });
    });

    host.querySelectorAll("[data-cfg-view]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const v = savedViews.find((x) => x.id === btn.dataset.cfgView);
        if (v) openViewModal("settings", v);
      });
    });

    host.querySelectorAll("[data-pick-mode]").forEach((btn) => {
      btn.addEventListener("click", () => {
        mode = btn.dataset.pickMode;
        renderAll();
      });
    });

    host.querySelector("#btn-new-view")?.addEventListener("click", () => {
      openViewModal("create", null);
    });
  };

  const openViewModal = (kind, existingView) => {
    const root = document.getElementById("modal-root");
    const isEdit = kind === "settings" && existingView;
    const typeDefs = [
      ["grid", "table-2", "Grid", "Spreadsheet cells, grouping & totals"],
      ["kanban", "kanban", "Kanban", "Draggable cards grouped by stage"],
      ["list", "list", "List", "Compact rows with status chips"],
      ["gallery", "layout-grid", "Gallery", "Visual cards with media covers"],
      ["calendar", "calendar", "Calendar", "Month & week view by date column"],
      ["form", "clipboard-list", "Form", "Structured intake form for inserts"],
    ];
    const defaultNameFor = (t) =>
      ({
        grid: "Filtered deals grid",
        kanban: "Q4 deal board",
        list: "Priority deal list",
        gallery: "Deal media cards",
        calendar: "Close schedule",
        form: "Inbound deal form",
      })[t] || "New view";

    let viewType = isEdit ? existingView.type : "kanban";
    let name = isEdit ? existingView.name : defaultNameFor(viewType);
    let nameTouched = Boolean(isEdit);
    let visibility = isEdit ? existingView.visibility : "shared";
    let cloneFrom = "";
    let stackCol = "stage";
    let laneAgg = "amount_usd:sum";
    let gridGroup = isEdit && existingView.grouped ? "stage" : "";
    let rowHeight = "medium";
    let calDateCol = "close_date";
    let calMode = "month";
    let galleryCover = "contract_blob";
    let galleryFit = "cover";
    let listTitle = "title";
    let listSub = "contact_id";
    let formHeading = "New deal intake";
    let selectedCols = new Set(["title", "contact_id", "stage", "amount_usd", "close_date", "proposal_doc"]);

    const dealCols = ["title", "contact_id", "stage", "amount_usd", "close_date", "proposal_doc", "contract_blob", "meta"];

    const renderTypeConfig = () => {
      const colChecks = `
        <div class="field">
          <label>Visible fields</label>
          <div class="check-grid">
            ${dealCols
              .map(
                (col) => `<label class="check-item mono">
                  <input type="checkbox" data-col-chk="${col}" ${selectedCols.has(col) ? "checked" : ""}>
                  <span>${col}</span>
                </label>`,
              )
              .join("")}
          </div>
        </div>`;

      if (viewType === "kanban") {
        return `
          <div class="config-box">
            <div style="font-weight:600;font-size:var(--text-label)">Kanban board configuration</div>
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <div class="field">
                <label for="vm-stack">Stack / Group column *</label>
                <select id="vm-stack" class="select select--sm">
                  <option value="stage" ${stackCol === "stage" ? "selected" : ""}>stage (check · 6 values)</option>
                  <option value="contact_id" ${stackCol === "contact_id" ? "selected" : ""}>contact_id (FK · contacts)</option>
                </select>
              </div>
              <div class="field">
                <label for="vm-agg">Lane header aggregate</label>
                <select id="vm-agg" class="select select--sm">
                  <option value="amount_usd:sum" ${laneAgg === "amount_usd:sum" ? "selected" : ""}>SUM(amount_usd)</option>
                  <option value="amount_usd:avg" ${laneAgg === "amount_usd:avg" ? "selected" : ""}>AVG(amount_usd)</option>
                  <option value="id:count" ${laneAgg === "id:count" ? "selected" : ""}>COUNT(rows)</option>
                </select>
              </div>
            </div>
            ${colChecks}
          </div>`;
      }
      if (viewType === "grid") {
        return `
          <div class="config-box">
            <div style="font-weight:600;font-size:var(--text-label)">Grid configuration</div>
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <div class="field">
                <label for="vm-group">Initial group by</label>
                <select id="vm-group" class="select select--sm">
                  <option value="" ${gridGroup === "" ? "selected" : ""}>None (flat rows)</option>
                  <option value="stage" ${gridGroup === "stage" ? "selected" : ""}>stage</option>
                  <option value="contact_id" ${gridGroup === "contact_id" ? "selected" : ""}>contact_id</option>
                </select>
              </div>
              <div class="field">
                <label for="vm-rh">Row density</label>
                <select id="vm-rh" class="select select--sm">
                  <option value="short" ${rowHeight === "short" ? "selected" : ""}>Short (compact)</option>
                  <option value="medium" ${rowHeight === "medium" ? "selected" : ""}>Medium (default)</option>
                  <option value="tall" ${rowHeight === "tall" ? "selected" : ""}>Tall</option>
                </select>
              </div>
            </div>
            ${colChecks}
          </div>`;
      }
      if (viewType === "calendar") {
        return `
          <div class="config-box">
            <div style="font-weight:600;font-size:var(--text-label)">Calendar configuration</div>
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <div class="field">
                <label for="vm-cal-col">Date column *</label>
                <select id="vm-cal-col" class="select select--sm">
                  <option value="close_date" ${calDateCol === "close_date" ? "selected" : ""}>close_date (date)</option>
                  <option value="created_at" ${calDateCol === "created_at" ? "selected" : ""}>created_at (timestamptz)</option>
                </select>
              </div>
              <div class="field">
                <label for="vm-cal-mode">Default range</label>
                <select id="vm-cal-mode" class="select select--sm">
                  <option value="month" ${calMode === "month" ? "selected" : ""}>Month</option>
                  <option value="week" ${calMode === "week" ? "selected" : ""}>Week</option>
                  <option value="day" ${calMode === "day" ? "selected" : ""}>Day</option>
                </select>
              </div>
            </div>
          </div>`;
      }
      if (viewType === "gallery") {
        return `
          <div class="config-box">
            <div style="font-weight:600;font-size:var(--text-label)">Gallery card configuration</div>
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <div class="field">
                <label for="vm-cover">Cover field</label>
                <select id="vm-cover" class="select select--sm">
                  <option value="contract_blob" ${galleryCover === "contract_blob" ? "selected" : ""}>contract_blob (blob://)</option>
                  <option value="proposal_doc" ${galleryCover === "proposal_doc" ? "selected" : ""}>proposal_doc (fs://)</option>
                  <option value="" ${galleryCover === "" ? "selected" : ""}>None (company initials)</option>
                </select>
              </div>
              <div class="field">
                <label for="vm-fit">Cover fit</label>
                <select id="vm-fit" class="select select--sm">
                  <option value="cover" ${galleryFit === "cover" ? "selected" : ""}>Cover (crop)</option>
                  <option value="contain" ${galleryFit === "contain" ? "selected" : ""}>Contain (fit)</option>
                </select>
              </div>
            </div>
            ${colChecks}
          </div>`;
      }
      if (viewType === "list") {
        return `
          <div class="config-box">
            <div style="font-weight:600;font-size:var(--text-label)">List row configuration</div>
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <div class="field">
                <label for="vm-lt">Primary title column</label>
                <select id="vm-lt" class="select select--sm">
                  <option value="title" ${listTitle === "title" ? "selected" : ""}>title</option>
                  <option value="id" ${listTitle === "id" ? "selected" : ""}>id</option>
                </select>
              </div>
              <div class="field">
                <label for="vm-ls">Subtitle column</label>
                <select id="vm-ls" class="select select--sm">
                  <option value="contact_id" ${listSub === "contact_id" ? "selected" : ""}>contact_id (FK)</option>
                  <option value="close_date" ${listSub === "close_date" ? "selected" : ""}>close_date</option>
                </select>
              </div>
            </div>
            ${colChecks}
          </div>`;
      }
      return `
        <div class="config-box">
          <div style="font-weight:600;font-size:var(--text-label)">Form intake configuration</div>
          <div class="field">
            <label for="vm-fh">Form heading</label>
            <input id="vm-fh" class="input input--sm" value="${escapeHtml(formHeading)}">
          </div>
          ${colChecks}
        </div>`;
    };

    const draw = () => {
      root.innerHTML = `
        <div class="modal-backdrop" id="vm-bg">
          <div class="modal-card" style="max-width:580px;max-height:90vh">
            <div class="modal-head">
              <div>
                <b>${isEdit ? `Configure view · ${escapeHtml(existingView.name)}` : `Create view on ${escapeHtml(activeTable)}`}</b>
                <div class="muted" style="font-size:11px;margin-top:2px">Persists in <code>brevity_control.ui_views</code></div>
              </div>
              <button type="button" class="btn btn--ghost btn--icon btn--sm" id="vm-close"><i data-lucide="x"></i></button>
            </div>
            <form id="vm-form" style="display:flex;flex-direction:column;min-height:0;overflow:hidden">
              <div class="modal-body" style="overflow-y:auto">
                ${
                  !isEdit
                    ? `<div class="field">
                        <label>View type</label>
                        <div class="type-grid">
                          ${typeDefs
                            .map(
                              ([t, ico, lbl, desc]) => `<button type="button" class="type-card ${viewType === t ? "is-selected" : ""}" data-pick-vtype="${t}">
                                <span class="type-card__head"><i data-lucide="${ico}"></i>${lbl}</span>
                                <span class="type-card__desc">${desc}</span>
                              </button>`,
                            )
                            .join("")}
                        </div>
                      </div>`
                    : ""
                }
                <div style="display:grid;grid-template-columns:1fr auto;gap:10px;align-items:end">
                  <div class="field">
                    <label for="vm-name">View name *</label>
                    <input id="vm-name" class="input" required value="${escapeHtml(name)}" placeholder="Q4 deal board">
                  </div>
                  <div class="field">
                    <label>Visibility</label>
                    <div class="segmented" role="group">
                      <button type="button" class="segmented__item ${visibility === "shared" ? "is-active" : ""}" data-vm-vis="shared"><i data-lucide="users"></i>Shared</button>
                      <button type="button" class="segmented__item ${visibility === "personal" ? "is-active" : ""}" data-vm-vis="personal"><i data-lucide="lock"></i>Personal</button>
                    </div>
                  </div>
                </div>
                ${
                  !isEdit
                    ? `<div class="field">
                        <label for="vm-clone">Copy filters &amp; sorts from (optional)</label>
                        <select id="vm-clone" class="select select--sm">
                          <option value="">Start with clean filters</option>
                          ${savedViews.map((sv) => `<option value="${sv.id}" ${cloneFrom === sv.id ? "selected" : ""}>${escapeHtml(sv.name)} (${sv.type})</option>`).join("")}
                        </select>
                      </div>`
                    : ""
                }
                ${renderTypeConfig()}
              </div>
              <div class="modal-foot" style="justify-content:space-between">
                <div class="toolbar-group">
                  ${
                    isEdit
                      ? `<button type="button" class="btn btn--sm" id="vm-dup"><i data-lucide="copy"></i>Duplicate</button>
                         <button type="button" class="btn btn--destructive btn--sm" id="vm-del"><i data-lucide="trash-2"></i>Delete</button>`
                      : `<span class="muted mono" style="font-size:11px">POST /v1/apps/crm/ui/views</span>`
                  }
                </div>
                <div class="toolbar-group">
                  <button type="button" class="btn btn--sm" id="vm-cancel">Cancel</button>
                  <button type="submit" class="btn btn--primary btn--sm"><i data-lucide="check"></i>${isEdit ? "Save view" : "Create view"}</button>
                </div>
              </div>
            </form>
          </div>
        </div>`;

      refreshIcons();
      const close = () => (root.innerHTML = "");
      root.querySelector("#vm-close").addEventListener("click", close);
      root.querySelector("#vm-cancel").addEventListener("click", close);
      root.querySelector("#vm-bg").addEventListener("click", (e) => {
        if (e.target.id === "vm-bg") close();
      });

      root.querySelectorAll("[data-pick-vtype]").forEach((btn) =>
        btn.addEventListener("click", () => {
          viewType = btn.dataset.pickVtype;
          if (!nameTouched) name = defaultNameFor(viewType);
          draw();
        }),
      );
      root.querySelector("#vm-name").addEventListener("input", (e) => {
        name = e.target.value;
        nameTouched = true;
      });
      root.querySelectorAll("[data-vm-vis]").forEach((btn) =>
        btn.addEventListener("click", () => {
          visibility = btn.dataset.vmVis;
          draw();
        }),
      );
      root.querySelector("#vm-clone")?.addEventListener("change", (e) => {
        cloneFrom = e.target.value;
      });
      root.querySelector("#vm-stack")?.addEventListener("change", (e) => (stackCol = e.target.value));
      root.querySelector("#vm-agg")?.addEventListener("change", (e) => (laneAgg = e.target.value));
      root.querySelector("#vm-group")?.addEventListener("change", (e) => (gridGroup = e.target.value));
      root.querySelector("#vm-rh")?.addEventListener("change", (e) => (rowHeight = e.target.value));
      root.querySelector("#vm-cal-col")?.addEventListener("change", (e) => (calDateCol = e.target.value));
      root.querySelector("#vm-cal-mode")?.addEventListener("change", (e) => (calMode = e.target.value));
      root.querySelector("#vm-cover")?.addEventListener("change", (e) => (galleryCover = e.target.value));
      root.querySelector("#vm-fit")?.addEventListener("change", (e) => (galleryFit = e.target.value));
      root.querySelector("#vm-lt")?.addEventListener("change", (e) => (listTitle = e.target.value));
      root.querySelector("#vm-ls")?.addEventListener("change", (e) => (listSub = e.target.value));
      root.querySelector("#vm-fh")?.addEventListener("input", (e) => (formHeading = e.target.value));
      root.querySelectorAll("[data-col-chk]").forEach((cb) =>
        cb.addEventListener("change", () => {
          if (cb.checked) selectedCols.add(cb.dataset.colChk);
          else selectedCols.delete(cb.dataset.colChk);
        }),
      );

      root.querySelector("#vm-dup")?.addEventListener("click", () => {
        const copy = {
          ...existingView,
          id: `v-${Date.now()}`,
          name: `${existingView.name} (copy)`,
        };
        savedViews.push(copy);
        activeViewId = copy.id;
        mode = copy.type;
        grouped = Boolean(copy.grouped);
        close();
        showToast(`Duplicated "${copy.name}"`);
        renderAll();
      });

      root.querySelector("#vm-del")?.addEventListener("click", () => {
        const idx = savedViews.findIndex((x) => x.id === existingView.id);
        if (idx >= 0 && savedViews.length > 1) {
          savedViews.splice(idx, 1);
          activeViewId = savedViews[0].id;
          mode = savedViews[0].type;
          grouped = Boolean(savedViews[0].grouped);
          close();
          showToast(`Deleted view "${existingView.name}"`);
          renderAll();
        } else {
          showToast("At least one view must remain", "warn");
        }
      });

      root.querySelector("#vm-form").addEventListener("submit", (e) => {
        e.preventDefault();
        const trimmed = name.trim();
        if (!trimmed) return;
        if (isEdit) {
          existingView.name = trimmed;
          existingView.visibility = visibility;
          existingView.grouped = viewType === "grid" && Boolean(gridGroup);
          grouped = Boolean(existingView.grouped);
          close();
          showToast(`Saved "${trimmed}" (${visibility}) via PATCH /v1/apps/crm/ui/views/${existingView.id}`);
          renderAll();
        } else {
          const created = {
            id: `v-${Date.now()}`,
            table: activeTable,
            name: trimmed,
            type: viewType,
            visibility,
            grouped: viewType === "grid" && Boolean(gridGroup),
          };
          savedViews.push(created);
          activeTable = "deals";
          activeViewId = created.id;
          mode = created.type;
          grouped = Boolean(created.grouped);
          forceEmpty = false;
          close();
          showToast(`Created ${viewType} view "${trimmed}" (${visibility})`);
          renderAll();
        }
      });
    };

    draw();
  };

  const renderViewTabs = () => {
    if (activeTable !== "deals") return "";
    const tabs = [
      ["grid", "table-2", "Grid"],
      ["list", "list", "List"],
      ["kanban", "kanban", "Kanban"],
      ["gallery", "layout-grid", "Gallery"],
      ["calendar", "calendar", "Calendar"],
      ["form", "clipboard-list", "Form"],
    ];
    return `
      <div class="view-tabs" role="tablist">
        ${tabs
          .map(
            ([m, icon, label]) => `<button type="button" class="view-tab ${mode === m ? "is-active" : ""}" data-view-tab="${m}">
              <i data-lucide="${icon}"></i>${label}
            </button>`,
          )
          .join("")}
        <button type="button" class="btn btn--ghost btn--xs" id="btn-tab-new-view" style="margin-left:auto"><i data-lucide="plus"></i>New view</button>
        <button type="button" class="btn btn--ghost btn--xs" id="btn-tab-cfg-view"><i data-lucide="sliders-horizontal"></i>Configure</button>
      </div>
    `;
  };

  const renderQueryToolbar = () => `
    <div class="toolbar-row">
      <div class="toolbar-group">
        <button type="button" class="btn btn--sm ${filterOpen || filterApplied ? "btn--primary" : ""}" id="btn-toggle-filter">
          <i data-lucide="filter"></i>Filter${filterApplied ? " (2)" : ""}
        </button>
        <button type="button" class="btn btn--sm" id="btn-toggle-sort">
          <i data-lucide="arrow-up-down"></i>Sort: ${escapeHtml(sortCol)} ${sortDir}
        </button>
        ${
          mode === "grid" && activeTable === "deals"
            ? `<button type="button" class="btn btn--sm ${grouped ? "btn--primary" : ""}" id="btn-toggle-group"><i data-lucide="layers"></i>Group: ${grouped ? "stage" : "off"}</button>`
            : ""
        }
        ${
          selectedIds.size > 0
            ? `<button type="button" class="btn btn--destructive btn--sm" id="btn-bulk-del"><i data-lucide="trash-2"></i>Delete (${selectedIds.size})</button>`
            : ""
        }
      </div>
      <div class="toolbar-group">
        <div class="input-group input-group--sm" style="width:210px">
          <i data-lucide="search"></i>
          <input type="search" id="db-search" value="${escapeHtml(searchText)}" placeholder="Quick search rows...">
        </div>
      </div>
    </div>
    ${
      filterOpen
        ? `<div class="filter-bar">
            <div class="filter-clause">
              <span class="badge badge--brand">WHERE</span>
              <span class="chip mono">amount_usd &gt;= 20000</span>
              <span class="badge badge--info">AND (</span>
              <span class="chip mono">stage = proposal</span>
              <span class="badge badge--warn">OR</span>
              <span class="chip mono">stage = negotiation</span>
              <span class="badge badge--info">)</span>
              <button type="button" class="btn btn--primary btn--xs" id="btn-apply-filter">${filterApplied ? "Active" : "Apply"}</button>
              <button type="button" class="btn btn--ghost btn--xs" id="btn-clear-filter">Clear</button>
            </div>
          </div>`
        : ""
    }
  `;

  const openCrossSurfacePreview = (ref) => {
    const root = document.getElementById("modal-root");
    const isBlob = ref.startsWith("blob://");
    root.innerHTML = `
      <div class="modal-backdrop">
        <div class="modal-card" style="max-width:560px">
          <div class="modal-head">
            <div style="display:flex;align-items:center;gap:8px">
              <i data-lucide="${isBlob ? "archive" : "file-code"}" style="width:16px;height:16px;color:var(--color-brand-fg)"></i>
              <b class="mono" style="font-size:12.5px">${escapeHtml(ref)}</b>
            </div>
            <button type="button" class="btn btn--ghost btn--icon btn--sm" id="cs-close"><i data-lucide="x"></i></button>
          </div>
          <div class="modal-body">
            <span class="badge ${isBlob ? "badge--info" : "badge--brand"}" style="align-self:flex-start">
              ${isBlob ? "Cross-surface Blob preview (read-only)" : "Cross-surface FS preview (editable in Files)"}
            </span>
            <pre class="mono" style="margin:0;padding:12px;border-radius:6px;background:var(--color-editor-bg);border:1px solid var(--color-line-subtle);font-size:12px;white-space:pre-wrap">${
              isBlob
                ? "MASTER SERVICES AGREEMENT — Acme Corp & Orbit Data Inc.\nRendered via presigned GET URL without leaving Database Studio."
                : "# November Pipeline Summary\n\n- Active pipeline: $424,500 across 8 deals.\n- Largest open opportunity: Orbit Data Enterprise ($110,000)."
            }</pre>
          </div>
          <div class="modal-foot">
            <a class="btn btn--sm" href="${isBlob ? "blobs.html?state=preview-pdf" : "files.html?state=editor-code"}">Open in ${isBlob ? "Blobs" : "Files"}</a>
            <button type="button" class="btn btn--primary btn--sm" id="cs-ok">Done</button>
          </div>
        </div>
      </div>`;
    refreshIcons();
    const close = () => (root.innerHTML = "");
    root.querySelector("#cs-close").addEventListener("click", close);
    root.querySelector("#cs-ok").addEventListener("click", close);
  };

  const renderContactsGrid = () => `
    <div class="grid-sheet-wrap">
      <table class="grid-sheet">
        <thead>
          <tr>
            <th>id</th><th>full_name</th><th>email</th><th>company</th><th>avatar_ref</th><th>embedding</th><th>notes</th>
          </tr>
        </thead>
        <tbody>
          ${contacts
            .map(
              (c) => `<tr>
                <td class="mono muted">${escapeHtml(c.id)}</td>
                <td style="font-weight:500">${escapeHtml(c.full_name)}</td>
                <td class="mono">${escapeHtml(c.email)}</td>
                <td>${escapeHtml(c.company)}</td>
                <td><button type="button" class="chip chip--link mono" data-cs-ref="${escapeHtml(c.avatar_ref)}"><i data-lucide="image"></i>${escapeHtml(c.avatar_ref.split("/").pop())}</button></td>
                <td><span class="badge badge--purple mono">${escapeHtml(c.embedding)}</span></td>
                <td class="secondary">${escapeHtml(c.notes)}</td>
              </tr>`,
            )
            .join("")}
        </tbody>
        <tfoot>
          <tr>
            <td colspan="7">COUNT ${contacts.length} · Schema: crm.contacts · PK: id (UUID)</td>
          </tr>
        </tfoot>
      </table>
    </div>
  `;

  const renderDealRow = (d) => {
    const c = contactById(d.contact_id);
    const checked = selectedIds.has(d.id) ? "checked" : "";
    const isEditTitle = editingCell && editingCell.id === d.id && editingCell.col === "title";
    const isEditAmt = editingCell && editingCell.id === d.id && editingCell.col === "amount_usd";
    return `<tr data-row-id="${d.id}">
      <td style="width:34px"><input type="checkbox" data-sel-row="${d.id}" ${checked}></td>
      <td style="width:34px"><button type="button" class="btn btn--ghost btn--icon btn--xs" data-open-drawer="${d.id}" title="Expand record"><i data-lucide="maximize-2"></i></button></td>
      <td data-edit-cell="${d.id}:title" style="font-weight:500;cursor:text">
        ${isEditTitle ? `<input class="cell-input" id="active-cell-input" value="${escapeHtml(d.title)}">` : escapeHtml(d.title)}
      </td>
      <td><span class="chip"><i data-lucide="link"></i>${escapeHtml(c ? `${c.full_name} · ${c.company}` : d.contact_id)}</span></td>
      <td>
        <select class="select select--sm" data-stage-sel="${d.id}" style="height:24px;font-size:11px">
          ${stages.map((s) => `<option value="${s}" ${s === d.stage ? "selected" : ""}>${s}</option>`).join("")}
        </select>
      </td>
      <td class="num mono" data-edit-cell="${d.id}:amount_usd" style="cursor:text">
        ${isEditAmt ? `<input class="cell-input" id="active-cell-input" type="number" value="${d.amount_usd}">` : usd(d.amount_usd)}
      </td>
      <td class="mono secondary">${escapeHtml(d.close_date)}</td>
      <td><button type="button" class="chip chip--link mono" data-cs-ref="${escapeHtml(d.proposal_doc)}"><i data-lucide="file-text"></i>${escapeHtml(d.proposal_doc.split("/").pop())}</button></td>
      <td class="mono muted" style="font-size:11px">${escapeHtml(JSON.stringify(d.meta))}</td>
    </tr>`;
  };

  const renderGridView = (rows) => {
    if (rows.length === 0) {
      return `<div class="empty-state">
        <div class="empty-state__icon"><i data-lucide="search-x"></i></div>
        <div style="font-weight:600;color:var(--color-fg)">No matching rows</div>
        <p class="secondary">Adjust your filter clauses or quick search to view deals.</p>
        <button type="button" class="btn btn--primary btn--sm" id="btn-reset-empty">Clear filters</button>
      </div>`;
    }
    const sum = rows.reduce((acc, r) => acc + Number(r.amount_usd || 0), 0);
    const avg = rows.length ? Math.round(sum / rows.length) : 0;

    let bodyHtml = "";
    if (grouped) {
      stages.forEach((st) => {
        const gRows = rows.filter((r) => r.stage === st);
        if (!gRows.length) return;
        const gSum = gRows.reduce((a, r) => a + r.amount_usd, 0);
        bodyHtml += `<tr class="group-row"><td colspan="9"><span class="badge ${stageTone(st)}" style="margin-right:8px">${st}</span> ${gRows.length} deals · SUM ${usd(gSum)}</td></tr>`;
        bodyHtml += gRows.map(renderDealRow).join("");
      });
    } else {
      bodyHtml = rows.map(renderDealRow).join("");
    }

    return `
      <div class="grid-sheet-wrap">
        <table class="grid-sheet">
          <thead>
            <tr>
              <th style="width:34px"></th>
              <th style="width:34px"></th>
              <th>title <span class="muted">text</span></th>
              <th>contact_id <span class="muted">FK→contacts</span></th>
              <th>stage <span class="muted">check</span></th>
              <th>amount_usd <span class="muted">int4</span></th>
              <th>close_date <span class="muted">date</span></th>
              <th>proposal_doc <span class="muted">fs://</span></th>
              <th>meta <span class="muted">jsonb</span></th>
            </tr>
          </thead>
          <tbody>${bodyHtml}</tbody>
          <tfoot>
            <tr>
              <td colspan="2"></td>
              <td>COUNT ${rows.length}</td>
              <td>UNIQUE ${new Set(rows.map((r) => r.contact_id)).size}</td>
              <td></td>
              <td>SUM ${usd(sum)} · AVG ${usd(avg)}</td>
              <td colspan="3">Click title or amount to edit inline</td>
            </tr>
          </tfoot>
        </table>
      </div>
    `;
  };

  const renderListView = (rows) => `
    <div class="list-view">
      ${rows
        .map((d) => {
          const c = contactById(d.contact_id);
          return `<div class="list-row" data-open-drawer="${d.id}">
            <div style="display:flex;flex-direction:column;gap:2px;min-width:0">
              <div style="font-weight:600">${escapeHtml(d.title)}</div>
              <div class="secondary" style="font-size:var(--text-label)">${escapeHtml(c ? `${c.full_name} · ${c.company}` : d.contact_id)} · Close ${escapeHtml(d.close_date)}</div>
            </div>
            <div style="display:flex;align-items:center;gap:8px;flex:none">
              <span class="badge ${stageTone(d.stage)}">${escapeHtml(d.stage)}</span>
              <span class="mono num" style="font-weight:600;min-width:78px;text-align:right">${usd(d.amount_usd)}</span>
            </div>
          </div>`;
        })
        .join("")}
    </div>
  `;

  const renderKanbanView = (rows) => `
    <div class="kanban-board">
      ${stages
        .map((st) => {
          const laneRows = rows.filter((r) => r.stage === st);
          const laneSum = laneRows.reduce((a, r) => a + r.amount_usd, 0);
          return `<div class="kanban-lane" data-lane="${st}">
            <div class="kanban-lane__head">
              <div style="display:flex;align-items:center;gap:6px">
                <span class="badge ${stageTone(st)}">${st}</span>
                <span class="muted num" style="font-size:11px">${laneRows.length}</span>
              </div>
              <span class="mono num secondary" style="font-size:11.5px">${usd(laneSum)}</span>
            </div>
            <div class="kanban-lane__cards">
              ${laneRows
                .map((d) => {
                  const c = contactById(d.contact_id);
                  return `<div class="kanban-card" draggable="true" data-card-id="${d.id}" data-open-drawer="${d.id}">
                    <div style="font-weight:600;font-size:13px">${escapeHtml(d.title)}</div>
                    <div class="secondary" style="font-size:12px">${escapeHtml(c ? `${c.company} · ${c.full_name}` : d.contact_id)}</div>
                    <div style="display:flex;justify-content:space-between;align-items:center;margin-top:2px">
                      <span class="mono num" style="font-weight:600;color:var(--color-brand-fg)">${usd(d.amount_usd)}</span>
                      <span class="mono muted" style="font-size:11px">${escapeHtml(d.close_date)}</span>
                    </div>
                  </div>`;
                })
                .join("")}
            </div>
            <div class="kanban-lane__foot">
              <button type="button" class="btn btn--ghost btn--sm" style="width:100%;justify-content:flex-start" data-quick-card="${st}"><i data-lucide="plus"></i>Add card</button>
            </div>
          </div>`;
        })
        .join("")}
    </div>
  `;

  const renderGalleryView = (rows) => `
    <div class="gallery-grid">
      ${rows
        .map((d) => {
          const c = contactById(d.contact_id);
          const initials = (c?.company || "DE").slice(0, 2).toUpperCase();
          return `<article class="gallery-card" data-open-drawer="${d.id}">
            <div class="gallery-card__cover">
              <div style="display:flex;align-items:center;gap:12px">
                <div class="avatar" style="width:42px;height:42px;font-size:14px">${escapeHtml(initials)}</div>
                <div>
                  <div class="mono num" style="font-size:18px;font-weight:600">${usd(d.amount_usd)}</div>
                  <div class="muted" style="font-size:11px">${escapeHtml(c?.company || "")}</div>
                </div>
              </div>
            </div>
            <div class="gallery-card__body">
              <div style="font-weight:600">${escapeHtml(d.title)}</div>
              <div style="display:flex;justify-content:space-between;align-items:center">
                <span class="badge ${stageTone(d.stage)}">${escapeHtml(d.stage)}</span>
                <span class="mono muted" style="font-size:11px">${escapeHtml(d.close_date)}</span>
              </div>
            </div>
          </article>`;
        })
        .join("")}
    </div>
  `;

  const renderCalendarView = (rows) => {
    const dows = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const cells = [];
    for (let i = 0; i < 2; i++) cells.push(`<div class="calendar-cell" style="opacity:0.35"></div>`);
    for (let day = 1; day <= 31; day++) {
      const iso = `2026-12-${String(day).padStart(2, "0")}`;
      const dayDeals = rows.filter((r) => r.close_date === iso);
      cells.push(`<div class="calendar-cell">
        <span class="calendar-cell__day">${day}</span>
        ${dayDeals.map((d) => `<button type="button" class="calendar-pill" data-open-drawer="${d.id}">${escapeHtml(d.title)} (${usd(d.amount_usd)})</button>`).join("")}
      </div>`);
    }
    return `
      <div class="calendar-wrap">
        <div style="display:flex;align-items:center;justify-content:space-between">
          <h2 style="font-size:var(--text-title);font-weight:600">December 2026 · Close dates</h2>
          <span class="badge badge--brand">Column: close_date</span>
        </div>
        <div class="calendar-grid">
          ${dows.map((d) => `<div class="calendar-dow">${d}</div>`).join("")}
          ${cells.join("")}
        </div>
      </div>
    `;
  };

  const renderFormView = () => `
    <div class="form-view-wrap">
      <form class="form-card" id="deal-intake-form">
        <div>
          <h2 style="font-size:var(--text-heading);font-weight:600">New deal intake</h2>
          <p class="secondary" style="margin-top:3px">Inserts directly via <code>POST /v1/apps/crm/db/tables/deals</code>.</p>
        </div>
        <div class="field">
          <label for="f-title">Deal title *</label>
          <input id="f-title" class="input" required placeholder="Acme Global Expansion">
        </div>
        <div class="field">
          <label for="f-contact">Contact (FK → contacts) *</label>
          <select id="f-contact" class="select">
            ${contacts.map((c) => `<option value="${c.id}">${escapeHtml(c.full_name)} · ${escapeHtml(c.company)}</option>`).join("")}
          </select>
        </div>
        <div style="display:grid;grid-template-columns:1fr 1fr;gap:12px">
          <div class="field">
            <label for="f-amount">Amount (USD) *</label>
            <input id="f-amount" class="input num" type="number" required value="35000" min="0">
          </div>
          <div class="field">
            <label for="f-stage">Stage</label>
            <select id="f-stage" class="select">
              ${stages.map((s) => `<option value="${s}">${s}</option>`).join("")}
            </select>
          </div>
        </div>
        <div class="field">
          <label for="f-date">Target close date</label>
          <input id="f-date" class="input mono" type="date" value="2026-12-26">
        </div>
        <div style="display:flex;justify-content:flex-end;gap:8px;margin-top:4px">
          <button type="button" class="btn" id="f-back">Back to grid</button>
          <button type="submit" class="btn btn--primary"><i data-lucide="plus"></i>Create deal</button>
        </div>
      </form>
    </div>
  `;

  const openQueryModal = (existingQuery) => {
    const root = document.getElementById("modal-root");
    const isEdit = Boolean(existingQuery);
    let qName = isEdit ? existingQuery.name : "Untitled SQL query";
    let qVis = isEdit ? existingQuery.visibility : "shared";
    let qScope = isEdit ? existingQuery.scope : sqlScope;

    const draw = () => {
      root.innerHTML = `
        <div class="modal-backdrop" id="qm-bg">
          <div class="modal-card">
            <div class="modal-head">
              <b>${isEdit ? "Edit saved query" : "Save SQL query"}</b>
              <button type="button" class="btn btn--ghost btn--icon btn--sm" id="qm-close"><i data-lucide="x"></i></button>
            </div>
            <form id="qm-form">
              <div class="modal-body">
                <div class="field">
                  <label for="qm-name">Query name *</label>
                  <input id="qm-name" class="input" required value="${escapeHtml(qName)}">
                </div>
                <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
                  <div class="field">
                    <label>Visibility</label>
                    <div class="segmented" role="group">
                      <button type="button" class="segmented__item ${qVis === "shared" ? "is-active" : ""}" data-qm-vis="shared"><i data-lucide="users"></i>Shared</button>
                      <button type="button" class="segmented__item ${qVis === "personal" ? "is-active" : ""}" data-qm-vis="personal"><i data-lucide="lock"></i>Personal</button>
                    </div>
                  </div>
                  <div class="field">
                    <label for="qm-scope">Scope</label>
                    <select id="qm-scope" class="select select--sm">
                      <option value="crm" ${qScope === "crm" ? "selected" : ""}>App: crm</option>
                      <option value="all" ${qScope === "all" ? "selected" : ""}>All tenant apps</option>
                    </select>
                  </div>
                </div>
              </div>
              <div class="modal-foot">
                <button type="button" class="btn btn--sm" id="qm-cancel">Cancel</button>
                <button type="submit" class="btn btn--primary btn--sm"><i data-lucide="save"></i>${isEdit ? "Update query" : "Save query"}</button>
              </div>
            </form>
          </div>
        </div>`;
      refreshIcons();
      const close = () => (root.innerHTML = "");
      root.querySelector("#qm-close").addEventListener("click", close);
      root.querySelector("#qm-cancel").addEventListener("click", close);
      root.querySelector("#qm-bg").addEventListener("click", (e) => {
        if (e.target.id === "qm-bg") close();
      });
      root.querySelector("#qm-name").addEventListener("input", (e) => (qName = e.target.value));
      root.querySelectorAll("[data-qm-vis]").forEach((btn) =>
        btn.addEventListener("click", () => {
          qVis = btn.dataset.qmVis;
          draw();
        }),
      );
      root.querySelector("#qm-scope").addEventListener("change", (e) => (qScope = e.target.value));
      root.querySelector("#qm-form").addEventListener("submit", (e) => {
        e.preventDefault();
        const trimmed = qName.trim();
        if (!trimmed) return;
        const currentSql = document.getElementById("sql-text")?.value ?? sqlDraft;
        sqlDraft = currentSql;
        sqlScope = qScope;
        if (isEdit) {
          existingQuery.name = trimmed;
          existingQuery.visibility = qVis;
          existingQuery.scope = qScope;
          existingQuery.sql = currentSql;
          existingQuery.params = sqlParam1 ? [sqlParam1] : [];
          showToast(`Updated saved query "${trimmed}"`);
        } else {
          const created = {
            id: `q-${Date.now()}`,
            name: trimmed,
            scope: qScope,
            visibility: qVis,
            sql: currentSql,
            params: sqlParam1 ? [sqlParam1] : [],
          };
          savedQueries.unshift(created);
          activeQueryId = created.id;
          showToast(`Saved "${trimmed}" via POST /v1/ui/queries`);
        }
        close();
        renderAll();
      });
    };
    draw();
  };

  const openDeleteQueryModal = (q) => {
    const root = document.getElementById("modal-root");
    root.innerHTML = `
      <div class="modal-backdrop" id="dq-bg">
        <div class="modal-card" style="max-width:420px">
          <div class="modal-head">
            <b>Delete saved query?</b>
            <button type="button" class="btn btn--ghost btn--icon btn--sm" id="dq-close"><i data-lucide="x"></i></button>
          </div>
          <div class="modal-body">
            <p class="secondary">Delete <b>${escapeHtml(q.name)}</b> (${q.visibility}) from <code>brevity_control.ui_saved_queries</code>? This action cannot be undone.</p>
          </div>
          <div class="modal-foot">
            <button type="button" class="btn btn--sm" id="dq-cancel">Cancel</button>
            <button type="button" class="btn btn--destructive btn--sm" id="dq-confirm"><i data-lucide="trash-2"></i>Delete query</button>
          </div>
        </div>
      </div>`;
    refreshIcons();
    const close = () => (root.innerHTML = "");
    root.querySelector("#dq-close").addEventListener("click", close);
    root.querySelector("#dq-cancel").addEventListener("click", close);
    root.querySelector("#dq-bg").addEventListener("click", (e) => {
      if (e.target.id === "dq-bg") close();
    });
    root.querySelector("#dq-confirm").addEventListener("click", () => {
      const idx = savedQueries.findIndex((x) => x.id === q.id);
      if (idx >= 0) savedQueries.splice(idx, 1);
      if (activeQueryId === q.id) {
        const next = savedQueries[0] || null;
        activeQueryId = next ? next.id : null;
        if (next) {
          sqlDraft = next.sql;
          sqlScope = next.scope;
          sqlParam1 = next.params[0] || "";
        }
      }
      close();
      showToast(`Deleted "${q.name}" via DELETE /v1/ui/queries/${q.id}`);
      renderAll();
    });
  };

  const renderSqlConsole = () => {
    const filterQ = sqlSearch.trim().toLowerCase();
    const visibleQueries = savedQueries.filter((sq) => !filterQ || sq.name.toLowerCase().includes(filterQ));
    const minVal = Number(sqlParam1 || 0);
    const agg = stages
      .map((st) => {
        const subset = deals.filter((d) => d.stage === st && d.amount_usd >= minVal);
        return { stage: st, count: subset.length, total: subset.reduce((a, d) => a + d.amount_usd, 0) };
      })
      .filter((r) => r.count > 0)
      .sort((a, b) => b.total - a.total);
    const lines = sqlDraft.split("\n").length;
    const gutter = Array.from({ length: Math.max(5, lines) }, (_, i) => i + 1).join("\n");

    return `
      <div class="sql-layout">
        <aside class="sql-saved" aria-label="Saved SQL queries">
          <div class="sql-saved__head">
            <div style="display:flex;align-items:center;justify-content:space-between">
              <span class="nav-group__label" style="padding:0">Saved queries (${savedQueries.length})</span>
              <button type="button" class="btn btn--ghost btn--icon btn--xs" id="btn-sq-add" title="Save current query"><i data-lucide="plus"></i></button>
            </div>
            <div class="input-group input-group--sm">
              <i data-lucide="search"></i>
              <input type="search" id="sq-search" value="${escapeHtml(sqlSearch)}" placeholder="Filter queries...">
            </div>
          </div>
          <div class="sql-saved__list">
            ${
              visibleQueries.length === 0
                ? `<div class="muted" style="padding:12px 8px;font-size:var(--text-label);text-align:center">No saved queries</div>`
                : visibleQueries
                    .map(
                      (sq) => `<div class="sql-saved__item ${sq.id === activeQueryId ? "is-active" : ""}" data-load-q="${sq.id}">
                        <div style="flex:1;min-width:0;display:flex;flex-direction:column;gap:4px">
                          <div class="truncate" style="font-size:var(--text-label);font-weight:500">${escapeHtml(sq.name)}</div>
                          <div style="display:flex;align-items:center;gap:4px;flex-wrap:wrap">
                            <span class="badge ${sq.visibility === "shared" ? "badge--brand" : ""}">${sq.visibility}</span>
                            <span class="badge mono">${sq.scope === "all" ? "all apps" : sq.scope}</span>
                          </div>
                        </div>
                        <div class="sql-saved__actions">
                          <button type="button" class="btn btn--ghost btn--icon btn--xs" data-edit-q="${sq.id}" title="Rename or change visibility"><i data-lucide="pencil"></i></button>
                          <button type="button" class="btn btn--ghost btn--icon btn--xs" data-del-q="${sq.id}" title="Delete saved query"><i data-lucide="trash-2"></i></button>
                        </div>
                      </div>`,
                    )
                    .join("")
            }
          </div>
        </aside>
        <div class="sql-main">
          <div class="toolbar-row">
            <div class="toolbar-group">
              <div class="segmented" role="group">
                <button type="button" class="segmented__item ${sqlScope === "crm" ? "is-active" : ""}" data-sql-scope="crm">App: crm</button>
                <button type="button" class="segmented__item ${sqlScope === "all" ? "is-active" : ""}" data-sql-scope="all">All tenant apps</button>
              </div>
            </div>
            <div class="toolbar-group">
              <span class="mono muted" style="font-size:11.5px">$1 =</span>
              <input class="input input--sm mono" id="sql-p1" style="width:92px" value="${escapeHtml(sqlParam1)}">
              <button type="button" class="btn btn--sm" id="btn-sql-explain"><i data-lucide="git-branch"></i>Explain</button>
              <button type="button" class="btn btn--primary btn--sm" id="btn-sql-run"><i data-lucide="play"></i>Run <span class="kbd">⌘↵</span></button>
            </div>
          </div>
          <div class="sql-editor-pane">
            <div class="monaco-shell">
              <div class="monaco-body">
                <pre class="monaco-gutter" id="sql-gutter">${gutter}</pre>
                <textarea class="monaco-textarea" id="sql-text" spellcheck="false">${escapeHtml(sqlDraft)}</textarea>
              </div>
              <div class="monaco-status">
                <span>PostgreSQL 16 · Role: u_9k4m2p7q_${sqlScope === "crm" ? "crm_rw" : "_all_rw"} · timeout 30s</span>
                <span>POST ${sqlScope === "crm" ? "/v1/apps/crm/db/sql" : "/v1/db/sql"}</span>
              </div>
            </div>
          </div>
          <div class="sql-results-pane">
            <div class="view-tabs">
              <button type="button" class="view-tab ${sqlTab === "results" ? "is-active" : ""}" data-sql-tab="results">Results (${agg.length} rows · 4 ms)</button>
              <button type="button" class="view-tab ${sqlTab === "explain" ? "is-active" : ""}" data-sql-tab="explain">EXPLAIN plan</button>
            </div>
            ${
              sqlTab === "results"
                ? `<div class="grid-sheet-wrap">
                    <table class="grid-sheet">
                      <thead><tr><th>stage</th><th>deals</th><th>total_usd</th></tr></thead>
                      <tbody>
                        ${agg.map((r) => `<tr><td><span class="badge ${stageTone(r.stage)}">${r.stage}</span></td><td class="mono num">${r.count}</td><td class="mono num">${usd(r.total)}</td></tr>`).join("")}
                      </tbody>
                    </table>
                  </div>`
                : `<pre class="mono" style="margin:0;padding:16px;font-size:12px;line-height:1.65;overflow:auto;color:var(--color-fg-secondary)">Sort  (cost=14.82..14.95 rows=5 width=48)
  Sort Key: (sum(amount_usd)) DESC
  -&gt;  HashAggregate  (cost=13.40..13.95 rows=5 width=48)
        Group Key: stage
        -&gt;  Seq Scan on crm.deals  (cost=0.00..12.10 rows=8 width=20)
              Filter: (amount_usd &gt;= $1)</pre>`
            }
          </div>
        </div>
      </div>
    `;
  };

  const renderErdView = () => `
    <div class="erd-stage">
      <div class="erd-canvas">
        <svg style="position:absolute;inset:0;width:100%;height:100%;pointer-events:none">
          <path d="M 454 74 C 374 74, 374 56, 294 56" fill="none" stroke="var(--color-brand)" stroke-width="2" stroke-dasharray="4 3"/>
          <circle cx="454" cy="74" r="4" fill="var(--color-brand)"/>
          <circle cx="294" cy="56" r="4" fill="var(--color-brand)"/>
          <text x="308" y="38" fill="var(--color-brand-fg)" font-family="Geist Mono, monospace" font-size="10.5">FK ON DELETE CASCADE</text>
        </svg>

        <div class="erd-table" style="left:4px;top:12px">
          <div class="erd-table__head">
            <span>contacts</span>
            <button type="button" class="btn btn--ghost btn--xs" data-jump-table="contacts">Open →</button>
          </div>
          <div class="erd-table__col"><span><b>PK</b> id</span><span class="muted">uuid</span></div>
          <div class="erd-table__col"><span>email</span><span class="muted">text · unique</span></div>
          <div class="erd-table__col"><span>full_name</span><span class="muted">text</span></div>
          <div class="erd-table__col"><span>company</span><span class="muted">text</span></div>
          <div class="erd-table__col"><span>embedding</span><span class="muted">vector(1536)</span></div>
          <div class="erd-table__col"><span>avatar_ref</span><span class="muted">text</span></div>
        </div>

        <div class="erd-table" style="left:454px;top:12px">
          <div class="erd-table__head">
            <span>deals</span>
            <button type="button" class="btn btn--ghost btn--xs" data-jump-table="deals">Open →</button>
          </div>
          <div class="erd-table__col"><span><b>PK</b> id</span><span class="muted">uuid</span></div>
          <div class="erd-table__col" style="background:var(--color-brand-subtle)"><span><b>FK</b> contact_id</span><span class="muted">uuid → contacts.id</span></div>
          <div class="erd-table__col"><span>title</span><span class="muted">text</span></div>
          <div class="erd-table__col"><span>amount_usd</span><span class="muted">int4</span></div>
          <div class="erd-table__col"><span>stage</span><span class="muted">text · check(6)</span></div>
          <div class="erd-table__col"><span>close_date</span><span class="muted">date</span></div>
          <div class="erd-table__col"><span>meta</span><span class="muted">jsonb</span></div>
        </div>
      </div>

      <div style="max-width:740px;border-radius:var(--radius-panel);background:var(--color-surface);border:1px solid var(--color-line);overflow:hidden">
        <div style="padding:10px 14px;border-bottom:1px solid var(--color-line-subtle);font-weight:600;display:flex;justify-content:space-between">
          <span>Applied .brevity migrations</span>
          <span class="muted mono" style="font-size:11.5px">crm._brevity_migrations</span>
        </div>
        <table class="data-table">
          <thead><tr><th>#</th><th>Migration ID</th><th>Checksum</th><th>Applied by</th><th>Applied at</th></tr></thead>
          <tbody>
            ${migrations
              .map(
                (m) => `<tr>
                  <td class="mono muted">${m.ordinal}</td>
                  <td class="mono" style="font-weight:500">${escapeHtml(m.id)}</td>
                  <td class="mono muted">${escapeHtml(m.checksum)}</td>
                  <td><span class="badge">${escapeHtml(m.appliedBy)}</span></td>
                  <td class="secondary">${escapeHtml(m.appliedAt)}</td>
                </tr>`,
              )
              .join("")}
          </tbody>
        </table>
      </div>
    </div>
  `;

  const renderDrawer = () => {
    const host = document.getElementById("drawer-root");
    if (!drawerDealId) {
      host.innerHTML = "";
      return;
    }
    const d = deals.find((x) => x.id === drawerDealId);
    if (!d) {
      host.innerHTML = "";
      return;
    }
    const c = contactById(d.contact_id);
    const siblingDeals = deals.filter((x) => x.contact_id === d.contact_id);
    host.innerHTML = `
      <div class="drawer-backdrop" id="dr-bg">
        <aside class="drawer-panel">
          <div class="preview-head">
            <div class="preview-head__title"><i data-lucide="file-spreadsheet"></i><span class="truncate">${escapeHtml(d.title)}</span><span class="mono muted">${d.id}</span></div>
            <button type="button" class="btn btn--ghost btn--icon btn--sm" id="dr-close"><i data-lucide="x"></i></button>
          </div>
          <div class="drawer-body">
            <div class="field">
              <label>Title</label>
              <input class="input" id="dr-title" value="${escapeHtml(d.title)}">
            </div>
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <div class="field">
                <label>Stage</label>
                <select class="select" id="dr-stage">
                  ${stages.map((s) => `<option value="${s}" ${s === d.stage ? "selected" : ""}>${s}</option>`).join("")}
                </select>
              </div>
              <div class="field">
                <label>Amount (USD)</label>
                <input class="input num" id="dr-amount" type="number" value="${d.amount_usd}">
              </div>
            </div>
            <div class="field">
              <label>Cross-surface links</label>
              <div style="display:flex;gap:8px;flex-wrap:wrap">
                <button type="button" class="chip chip--link mono" data-cs-ref="${escapeHtml(d.proposal_doc)}"><i data-lucide="file-code"></i>${escapeHtml(d.proposal_doc)}</button>
                ${d.contract_blob ? `<button type="button" class="chip chip--link mono" data-cs-ref="${escapeHtml(d.contract_blob)}"><i data-lucide="archive"></i>${escapeHtml(d.contract_blob)}</button>` : ""}
              </div>
            </div>
            <div class="field">
              <label>meta (jsonb)</label>
              <pre class="mono" style="margin:0;padding:10px;border-radius:6px;background:var(--color-editor-bg);border:1px solid var(--color-line-subtle);font-size:12px">${escapeHtml(JSON.stringify(d.meta, null, 2))}</pre>
            </div>
            <div style="padding:12px;border-radius:var(--radius-panel);background:var(--color-raised);border:1px solid var(--color-line-subtle);display:flex;flex-direction:column;gap:8px">
              <div style="font-weight:600;font-size:var(--text-label);display:flex;align-items:center;gap:6px"><i data-lucide="link" style="width:13px;height:13px;color:var(--color-brand-fg)"></i>Linked contact (FK)</div>
              <div style="font-weight:600">${escapeHtml(c?.full_name || "")} · ${escapeHtml(c?.company || "")}</div>
              <div class="mono secondary" style="font-size:11.5px">${escapeHtml(c?.email || "")}</div>
              <div class="secondary" style="font-size:12px">${escapeHtml(c?.notes || "")}</div>
              <div class="muted" style="font-size:11px;margin-top:4px">All deals for this contact (${siblingDeals.length}):</div>
              ${siblingDeals.map((sd) => `<div style="display:flex;justify-content:space-between;font-size:12px"><span>${escapeHtml(sd.title)}</span><span class="mono">${usd(sd.amount_usd)}</span></div>`).join("")}
            </div>
          </div>
          <div class="modal-foot">
            <button type="button" class="btn btn--sm" id="dr-cancel">Close</button>
            <button type="button" class="btn btn--primary btn--sm" id="dr-save"><i data-lucide="save"></i>Save record</button>
          </div>
        </aside>
      </div>
    `;
    const close = () => {
      drawerDealId = null;
      renderDrawer();
    };
    host.querySelector("#dr-close").addEventListener("click", close);
    host.querySelector("#dr-cancel").addEventListener("click", close);
    host.querySelector("#dr-bg").addEventListener("click", (e) => {
      if (e.target.id === "dr-bg") close();
    });
    host.querySelector("#dr-save").addEventListener("click", () => {
      d.title = host.querySelector("#dr-title").value.trim() || d.title;
      d.stage = host.querySelector("#dr-stage").value;
      d.amount_usd = Number(host.querySelector("#dr-amount").value) || 0;
      showToast(`Updated deal ${d.id} via PATCH`);
      close();
      renderAll();
    });
    host.querySelectorAll("[data-cs-ref]").forEach((btn) => {
      btn.addEventListener("click", () => openCrossSurfacePreview(btn.dataset.csRef));
    });
    refreshIcons();
  };

  const renderMain = () => {
    const host = document.getElementById("db-main");
    if (mode === "sql") {
      host.innerHTML = renderSqlConsole();
      host.querySelector("#btn-sq-add")?.addEventListener("click", () => openQueryModal(null));
      host.querySelector("#sq-search")?.addEventListener("input", (e) => {
        sqlSearch = e.target.value;
        renderMain();
        refreshIcons();
        const inp = document.getElementById("sq-search");
        inp?.focus();
        inp?.setSelectionRange(sqlSearch.length, sqlSearch.length);
      });
      host.querySelectorAll("[data-load-q]").forEach((row) =>
        row.addEventListener("click", (e) => {
          if (e.target.closest("button")) return;
          const sq = savedQueries.find((x) => x.id === row.dataset.loadQ);
          if (!sq) return;
          activeQueryId = sq.id;
          sqlDraft = sq.sql;
          sqlScope = sq.scope;
          sqlParam1 = sq.params[0] || "";
          renderAll();
        }),
      );
      host.querySelectorAll("[data-edit-q]").forEach((btn) =>
        btn.addEventListener("click", (e) => {
          e.stopPropagation();
          const sq = savedQueries.find((x) => x.id === btn.dataset.editQ);
          if (sq) openQueryModal(sq);
        }),
      );
      host.querySelectorAll("[data-del-q]").forEach((btn) =>
        btn.addEventListener("click", (e) => {
          e.stopPropagation();
          const sq = savedQueries.find((x) => x.id === btn.dataset.delQ);
          if (sq) openDeleteQueryModal(sq);
        }),
      );
      host.querySelector("#sql-text")?.addEventListener("input", (e) => {
        sqlDraft = e.target.value;
        const lines = sqlDraft.split("\n").length;
        host.querySelector("#sql-gutter").textContent = Array.from({ length: Math.max(5, lines) }, (_, i) => i + 1).join("\n");
      });
      host.querySelectorAll("[data-sql-scope]").forEach((b) =>
        b.addEventListener("click", () => {
          sqlScope = b.dataset.sqlScope;
          renderAll();
        }),
      );
      host.querySelector("#sql-p1")?.addEventListener("change", (e) => {
        sqlParam1 = e.target.value;
        renderAll();
      });
      host.querySelectorAll("[data-sql-tab]").forEach((b) =>
        b.addEventListener("click", () => {
          sqlTab = b.dataset.sqlTab;
          renderAll();
        }),
      );
      host.querySelector("#btn-sql-run")?.addEventListener("click", () => {
        sqlParam1 = host.querySelector("#sql-p1").value;
        sqlTab = "results";
        showToast("Query executed in 4 ms");
        renderAll();
      });
      host.querySelector("#btn-sql-explain")?.addEventListener("click", () => {
        sqlTab = "explain";
        renderAll();
      });
      return;
    }

    if (mode === "erd") {
      host.innerHTML = renderErdView();
      host.querySelectorAll("[data-jump-table]").forEach((b) =>
        b.addEventListener("click", () => {
          activeTable = b.dataset.jumpTable;
          mode = "grid";
          renderAll();
        }),
      );
      return;
    }

    const rows = filteredDeals();
    let content = "";
    if (activeTable === "contacts") {
      content = renderContactsGrid();
    } else if (mode === "grid") {
      content = renderGridView(rows);
    } else if (mode === "list") {
      content = renderListView(rows);
    } else if (mode === "kanban") {
      content = renderKanbanView(rows);
    } else if (mode === "gallery") {
      content = renderGalleryView(rows);
    } else if (mode === "calendar") {
      content = renderCalendarView(rows);
    } else if (mode === "form") {
      content = renderFormView();
    }

    host.innerHTML = `${renderViewTabs()}${mode !== "form" ? renderQueryToolbar() : ""}${content}`;

    host.querySelectorAll("[data-view-tab]").forEach((btn) =>
      btn.addEventListener("click", () => {
        mode = btn.dataset.viewTab;
        if (mode !== "grid") grouped = false;
        const match = savedViews.find((v) => v.type === mode && Boolean(v.grouped) === grouped);
        if (match) activeViewId = match.id;
        renderAll();
      }),
    );

    host.querySelector("#btn-tab-new-view")?.addEventListener("click", () => openViewModal("create", null));
    host.querySelector("#btn-tab-cfg-view")?.addEventListener("click", () => {
      const cur = savedViews.find((v) => v.id === activeViewId) || savedViews[0];
      if (cur) openViewModal("settings", cur);
    });

    host.querySelector("#btn-toggle-filter")?.addEventListener("click", () => {
      filterOpen = !filterOpen;
      renderAll();
    });
    host.querySelector("#btn-apply-filter")?.addEventListener("click", () => {
      filterApplied = !filterApplied;
      forceEmpty = false;
      renderAll();
    });
    host.querySelector("#btn-clear-filter")?.addEventListener("click", () => {
      filterApplied = false;
      filterOpen = false;
      forceEmpty = false;
      searchText = "";
      renderAll();
    });
    host.querySelector("#btn-reset-empty")?.addEventListener("click", () => {
      filterApplied = false;
      forceEmpty = false;
      searchText = "";
      renderAll();
    });
    host.querySelector("#btn-toggle-sort")?.addEventListener("click", () => {
      sortDir = sortDir === "desc" ? "asc" : "desc";
      renderAll();
    });
    host.querySelector("#btn-toggle-group")?.addEventListener("click", () => {
      grouped = !grouped;
      renderAll();
    });
    host.querySelector("#db-search")?.addEventListener("input", (e) => {
      searchText = e.target.value;
      forceEmpty = false;
      renderMain();
      refreshIcons();
      const inp = document.getElementById("db-search");
      inp?.focus();
      inp?.setSelectionRange(searchText.length, searchText.length);
    });
    host.querySelector("#btn-bulk-del")?.addEventListener("click", () => {
      for (let i = deals.length - 1; i >= 0; i--) {
        if (selectedIds.has(deals[i].id)) deals.splice(i, 1);
      }
      showToast(`Deleted ${selectedIds.size} selected rows`);
      selectedIds.clear();
      renderAll();
    });

    host.querySelectorAll("[data-sel-row]").forEach((cb) =>
      cb.addEventListener("change", () => {
        if (cb.checked) selectedIds.add(cb.dataset.selRow);
        else selectedIds.delete(cb.dataset.selRow);
        renderAll();
      }),
    );

    host.querySelectorAll("[data-open-drawer]").forEach((el) =>
      el.addEventListener("click", (e) => {
        if (e.target.closest("input, select, button[data-cs-ref]")) return;
        drawerDealId = el.dataset.openDrawer;
        renderDrawer();
      }),
    );

    host.querySelectorAll("[data-cs-ref]").forEach((btn) =>
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        openCrossSurfacePreview(btn.dataset.csRef);
      }),
    );

    host.querySelectorAll("[data-stage-sel]").forEach((sel) =>
      sel.addEventListener("change", () => {
        const d = deals.find((x) => x.id === sel.dataset.stageSel);
        if (d) {
          d.stage = sel.value;
          showToast(`Updated ${d.title} → ${d.stage}`);
          renderAll();
        }
      }),
    );

    host.querySelectorAll("[data-edit-cell]").forEach((td) =>
      td.addEventListener("click", () => {
        const [id, col] = td.dataset.editCell.split(":");
        if (editingCell && editingCell.id === id && editingCell.col === col) return;
        editingCell = { id, col };
        renderMain();
        refreshIcons();
        const inp = document.getElementById("active-cell-input");
        if (inp) {
          inp.focus();
          inp.select();
          const commit = () => {
            const d = deals.find((x) => x.id === id);
            if (d) {
              d[col] = col === "amount_usd" ? Number(inp.value) || 0 : inp.value.trim() || d[col];
              showToast(`Saved ${col} on ${d.id}`);
            }
            editingCell = null;
            renderAll();
          };
          inp.addEventListener("blur", commit);
          inp.addEventListener("keydown", (e) => {
            if (e.key === "Enter") commit();
            if (e.key === "Escape") {
              editingCell = null;
              renderAll();
            }
          });
        }
      }),
    );

    let draggedId = null;
    host.querySelectorAll("[data-card-id]").forEach((card) => {
      card.addEventListener("dragstart", () => {
        draggedId = card.dataset.cardId;
        card.classList.add("is-dragging");
      });
      card.addEventListener("dragend", () => {
        card.classList.remove("is-dragging");
        host.querySelectorAll(".kanban-lane").forEach((l) => l.classList.remove("is-drop-target"));
      });
    });
    host.querySelectorAll("[data-lane]").forEach((lane) => {
      lane.addEventListener("dragover", (e) => {
        e.preventDefault();
        lane.classList.add("is-drop-target");
      });
      lane.addEventListener("dragleave", () => lane.classList.remove("is-drop-target"));
      lane.addEventListener("drop", (e) => {
        e.preventDefault();
        lane.classList.remove("is-drop-target");
        if (!draggedId) return;
        const d = deals.find((x) => x.id === draggedId);
        const nextStage = lane.dataset.lane;
        if (d && d.stage !== nextStage) {
          d.stage = nextStage;
          showToast(`PATCH deals?id=eq.${d.id} → stage=${nextStage}`);
          renderAll();
        }
      });
    });

    host.querySelectorAll("[data-quick-card]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const st = btn.dataset.quickCard;
        const nextNum = 109 + deals.length;
        deals.unshift({
          id: `d-${nextNum}`,
          contact_id: "c-01",
          title: `New ${st} opportunity`,
          amount_usd: 25000,
          stage: st,
          close_date: "2026-12-27",
          proposal_doc: "fs://imports/schema_notes.md",
          contract_blob: "",
          meta: { source: "kanban" },
        });
        showToast(`Inserted deal in ${st}`);
        renderAll();
      }),
    );

    host.querySelector("#f-back")?.addEventListener("click", () => {
      mode = "grid";
      renderAll();
    });
    host.querySelector("#deal-intake-form")?.addEventListener("submit", (e) => {
      e.preventDefault();
      const title = host.querySelector("#f-title").value.trim();
      const contact_id = host.querySelector("#f-contact").value;
      const amount_usd = Number(host.querySelector("#f-amount").value) || 0;
      const stage = host.querySelector("#f-stage").value;
      const close_date = host.querySelector("#f-date").value || "2026-12-26";
      deals.unshift({
        id: `d-${110 + deals.length}`,
        contact_id,
        title,
        amount_usd,
        stage,
        close_date,
        proposal_doc: "fs://imports/schema_notes.md",
        contract_blob: "",
        meta: { source: "form" },
      });
      showToast(`Inserted "${title}" via Form view`);
      mode = "grid";
      renderAll();
    });
  };

  const renderAll = () => {
    renderHeader();
    renderDbNav();
    renderMain();
    renderDrawer();
    refreshIcons();
  };

  renderAll();
  if (openModalOnLoad === "create") {
    openViewModal("create", null);
  } else if (openModalOnLoad === "settings") {
    const cur = savedViews.find((v) => v.id === activeViewId) || savedViews[0];
    if (cur) openViewModal("settings", cur);
  }
});
