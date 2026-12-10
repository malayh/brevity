document.addEventListener("DOMContentLoaded", () => {
  const { renderSidebar, refreshIcons, showToast, escapeHtml, getState } = window.BrevityMock;
  renderSidebar("blobs");

  const stateParam = getState("bucket-folders");
  const buckets = structuredClone(window.BREVITY_STORY.buckets);

  let activeBucket = "attachments";
  let prefix = "";
  let selectedKey = null;
  let filterText = "";

  if (stateParam === "bucket-folders") {
    activeBucket = "attachments";
    prefix = "";
    selectedKey = "contracts/2026/acme-msa.pdf";
  } else if (stateParam === "preview-pdf") {
    activeBucket = "attachments";
    prefix = "contracts/2026/";
    selectedKey = "contracts/2026/acme-msa.pdf";
  } else if (stateParam === "preview-text-ro") {
    activeBucket = "exports";
    prefix = "2026-12/";
    selectedKey = "2026-12/pipeline_summary.json";
  } else if (stateParam === "presign-modal") {
    activeBucket = "attachments";
    prefix = "contracts/2026/";
    selectedKey = "contracts/2026/acme-msa.pdf";
  } else if (stateParam === "empty") {
    activeBucket = "attachments";
    prefix = "empty-prefix/";
    selectedKey = null;
  }

  const formatBytes = (b) => {
    if (b < 1024) return `${b} B`;
    if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
    return `${(b / (1024 * 1024)).toFixed(1)} MB`;
  };

  const currentBucketObj = () => buckets.find((b) => b.name === activeBucket) || buckets[0];

  const iconFor = (o) => {
    if (o.kind === "pdf") return "file-text";
    if (o.kind === "image") return "image";
    if (o.kind === "video") return "film";
    if (o.kind === "text") return "file-json";
    return "file-archive";
  };

  const renderBuckets = () => {
    const host = document.getElementById("blob-buckets");
    host.innerHTML = `
      <div class="nav-group__label">App buckets</div>
      ${buckets
        .map((b) => {
          const active = b.name === activeBucket ? "is-active" : "";
          return `<button type="button" class="tree-row ${active}" data-bucket="${escapeHtml(b.name)}">
            <i data-lucide="archive"></i>
            <span class="truncate" style="flex:1">${escapeHtml(b.name)}</span>
            ${b.publicRead ? '<span class="badge badge--warn">pub</span>' : `<span class="muted num">${b.objects.length}</span>`}
          </button>`;
        })
        .join("")}
      <div style="margin-top:12px;padding:10px;border-radius:var(--radius-control);background:var(--color-raised);border:1px solid var(--color-line-subtle);font-size:11px;color:var(--color-fg-secondary)">
        <div style="font-weight:600;color:var(--color-fg);margin-bottom:4px">S3 virtual bucket</div>
        <div class="mono truncate">crm--${escapeHtml(activeBucket)}</div>
      </div>
    `;
    host.querySelectorAll("[data-bucket]").forEach((btn) => {
      btn.addEventListener("click", () => {
        activeBucket = btn.dataset.bucket;
        prefix = "";
        selectedKey = null;
        renderAll();
      });
    });
  };

  const renderCrumbs = () => {
    const segs = prefix ? prefix.replace(/\/$/, "").split("/") : [];
    const items = [`<button type="button" data-prefix="">${escapeHtml(activeBucket)}</button>`];
    let acc = "";
    segs.forEach((s, idx) => {
      acc += `${s}/`;
      const cls = idx === segs.length - 1 ? "is-current" : "";
      items.push(`<i data-lucide="chevron-right"></i><button type="button" class="${cls}" data-prefix="${escapeHtml(acc)}">${escapeHtml(s)}</button>`);
    });
    const host = document.getElementById("blob-crumbs");
    host.innerHTML = items.join("");
    host.querySelectorAll("[data-prefix]").forEach((btn) => {
      btn.addEventListener("click", () => {
        prefix = btn.dataset.prefix;
        renderAll();
      });
    });
  };

  const listAtPrefix = () => {
    const b = currentBucketObj();
    const folders = new Set();
    const objs = [];
    const q = filterText.trim().toLowerCase();
    b.objects.forEach((o) => {
      if (!o.key.startsWith(prefix)) return;
      const rest = o.key.slice(prefix.length);
      const slash = rest.indexOf("/");
      if (slash >= 0) {
        const folderPrefix = prefix + rest.slice(0, slash + 1);
        if (!q || folderPrefix.toLowerCase().includes(q)) folders.add(folderPrefix);
      } else if (!q || rest.toLowerCase().includes(q)) {
        objs.push(o);
      }
    });
    return { folders: [...folders].sort(), objects: objs };
  };

  const renderCenter = () => {
    const host = document.getElementById("blob-center");
    const { folders, objects } = listAtPrefix();
    document.getElementById("blob-count").textContent = `${folders.length} prefixes · ${objects.length} objects`;

    if (folders.length === 0 && objects.length === 0) {
      host.innerHTML = `
        <div class="empty-state">
          <div class="empty-state__icon"><i data-lucide="archive"></i></div>
          <h2 style="font-size:var(--text-title);font-weight:600;color:var(--color-fg)">No objects under this prefix</h2>
          <p class="secondary" style="max-width:36ch">Upload files into <code>${escapeHtml(activeBucket)}/${escapeHtml(prefix)}</code> or use the S3 gateway at <code>:9001</code>.</p>
          <button type="button" class="btn btn--primary btn--sm" id="empty-blob-up"><i data-lucide="upload"></i>Upload object</button>
        </div>`;
      host.querySelector("#empty-blob-up")?.addEventListener("click", () => showToast("Uploads via PUT /v1/apps/crm/blobs/..."));
      return;
    }

    host.innerHTML = `
      <div class="file-table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>Key</th>
              <th>Content-Type</th>
              <th>Size</th>
              <th>Last modified</th>
              <th style="width:92px"></th>
            </tr>
          </thead>
          <tbody>
            ${folders
              .map(
                (p) => `<tr data-open-prefix="${escapeHtml(p)}">
                  <td><div style="display:flex;align-items:center;gap:8px;font-weight:500"><i data-lucide="folder" style="width:15px;height:15px;color:var(--color-brand-fg)"></i><span class="mono">${escapeHtml(p.slice(prefix.length))}</span></div></td>
                  <td class="muted">prefix</td>
                  <td class="muted">—</td>
                  <td class="muted">—</td>
                  <td></td>
                </tr>`,
              )
              .join("")}
            ${objects
              .map((o) => {
                const isSel = o.key === selectedKey;
                return `<tr class="${isSel ? "is-selected" : ""}" data-select-blob="${escapeHtml(o.key)}">
                  <td><div style="display:flex;align-items:center;gap:8px"><i data-lucide="${iconFor(o)}" style="width:15px;height:15px;color:var(--color-fg-muted)"></i><span class="mono">${escapeHtml(o.key.slice(prefix.length))}</span></div></td>
                  <td class="mono secondary" style="font-size:11.5px">${escapeHtml(o.mime)}</td>
                  <td class="num secondary">${formatBytes(o.size)}</td>
                  <td class="secondary">${escapeHtml(o.lastModified)}</td>
                  <td style="text-align:right">
                    <button type="button" class="btn btn--ghost btn--icon btn--xs" data-presign-key="${escapeHtml(o.key)}" title="Presign URL"><i data-lucide="link-2"></i></button>
                    <button type="button" class="btn btn--ghost btn--icon btn--xs" data-del-blob="${escapeHtml(o.key)}" title="Delete object"><i data-lucide="trash-2"></i></button>
                  </td>
                </tr>`;
              })
              .join("")}
          </tbody>
        </table>
      </div>
    `;

    host.querySelectorAll("[data-open-prefix]").forEach((tr) => {
      tr.addEventListener("click", () => {
        prefix = tr.dataset.openPrefix;
        renderAll();
      });
    });

    host.querySelectorAll("[data-select-blob]").forEach((tr) => {
      tr.addEventListener("click", (e) => {
        if (e.target.closest("button")) return;
        selectedKey = tr.dataset.selectBlob;
        renderAll();
      });
    });

    host.querySelectorAll("[data-presign-key]").forEach((btn) => {
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        openPresignModal(btn.dataset.presignKey);
      });
    });

    host.querySelectorAll("[data-del-blob]").forEach((btn) => {
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        const b = currentBucketObj();
        const idx = b.objects.findIndex((o) => o.key === btn.dataset.delBlob);
        if (idx >= 0) {
          const removed = b.objects.splice(idx, 1)[0];
          if (selectedKey === removed.key) selectedKey = null;
          showToast(`Deleted blob ${removed.key}`);
          renderAll();
        }
      });
    });
  };

  const renderPreview = () => {
    const host = document.getElementById("blob-preview");
    const b = currentBucketObj();
    const obj = b.objects.find((o) => o.key === selectedKey);

    if (!obj) {
      host.innerHTML = `
        <div class="empty-state">
          <div class="empty-state__icon"><i data-lucide="panel-right"></i></div>
          <div style="font-weight:600;color:var(--color-fg)">No blob selected</div>
          <p class="secondary" style="max-width:30ch">Select an object to inspect metadata, preview media read-only, or generate a presigned URL.</p>
        </div>`;
      return;
    }

    const head = `
      <div class="preview-head">
        <div class="preview-head__title"><i data-lucide="${iconFor(obj)}"></i><span class="mono truncate">${escapeHtml(obj.key)}</span></div>
        <div class="toolbar-group">
          <button type="button" class="btn btn--sm" id="btn-prev-presign"><i data-lucide="link-2"></i>Presign</button>
          <button type="button" class="btn btn--primary btn--sm" id="btn-prev-dl"><i data-lucide="download"></i>Download</button>
        </div>
      </div>
    `;

    if (obj.kind === "text") {
      const lines = obj.content.split("\n");
      const gutter = lines.map((_, i) => i + 1).join("\n");
      host.innerHTML = `
        ${head}
        <div class="ro-banner"><i data-lucide="lock" style="width:14px;height:14px"></i>Blobs are immutable — preview is read-only. Upload a new object to replace.</div>
        <div class="monaco-shell">
          <div class="monaco-body">
            <pre class="monaco-gutter">${gutter}</pre>
            <pre class="monaco-textarea" style="user-select:text">${escapeHtml(obj.content)}</pre>
          </div>
          <div class="monaco-status">
            <span>READ-ONLY · ${escapeHtml((obj.lang || "text").toUpperCase())}</span>
            <span>ETag ${escapeHtml(obj.etag)} · ${formatBytes(obj.size)}</span>
          </div>
        </div>
      `;
    } else if (obj.kind === "pdf") {
      host.innerHTML = `
        ${head}
        <div class="media-stage">
          <div class="media-card" style="padding:0;overflow:hidden">
            <div style="padding:20px 22px;background:#f8fafc;color:#0f172a;border-bottom:1px solid var(--color-line);display:flex;flex-direction:column;gap:8px;min-height:230px">
              <div style="display:flex;justify-content:space-between;align-items:center;border-bottom:1px solid #cbd5e1;padding-bottom:8px">
                <b style="font-size:14px">MASTER SERVICES AGREEMENT</b>
                <span class="mono" style="font-size:11px;color:#475569">Page 1 of 12</span>
              </div>
              <p style="font-size:12px;color:#334155;line-height:1.6">This Agreement is entered into as of December 10, 2026 between <b>Acme Corp</b> and <b>Orbit Data Inc.</b> governing hosted System of Records storage and point-in-time recovery SLAs.</p>
              <div style="margin-top:auto;font-size:11px;color:#64748b" class="mono">Rendered via short-lived presigned GET iframe</div>
            </div>
            <div style="padding:14px">
              <dl class="meta-kv">
                <dt>S3 URI</dt><dd class="mono">s3://crm--${escapeHtml(activeBucket)}/${escapeHtml(obj.key)}</dd>
                <dt>Size</dt><dd class="num">${formatBytes(obj.size)}</dd>
                <dt>ETag</dt><dd class="mono">${escapeHtml(obj.etag)}</dd>
                <dt>Modified</dt><dd>${escapeHtml(obj.lastModified)}</dd>
              </dl>
            </div>
          </div>
        </div>
      `;
    } else if (obj.kind === "image") {
      host.innerHTML = `
        ${head}
        <div class="media-stage">
          <svg viewBox="0 0 180 180" width="160" height="160" style="border-radius:16px;border:1px solid var(--color-line)">
            <rect width="180" height="180" fill="var(--color-raised)"/>
            <circle cx="90" cy="90" r="56" fill="${obj.accent || "#2dd4bf"}" fill-opacity="0.22" stroke="${obj.accent || "#2dd4bf"}" stroke-width="2"/>
            <text x="90" y="102" text-anchor="middle" fill="var(--color-fg)" font-size="34" font-weight="600" font-family="Geist, sans-serif">${escapeHtml(obj.initials || "IMG")}</text>
          </svg>
          <div class="media-card">
            <dl class="meta-kv">
              <dt>S3 URI</dt><dd class="mono">s3://crm--${escapeHtml(activeBucket)}/${escapeHtml(obj.key)}</dd>
              <dt>MIME type</dt><dd class="mono">${escapeHtml(obj.mime)}</dd>
              <dt>Size</dt><dd class="num">${formatBytes(obj.size)}</dd>
              <dt>ETag</dt><dd class="mono">${escapeHtml(obj.etag)}</dd>
            </dl>
          </div>
        </div>
      `;
    } else {
      host.innerHTML = `
        ${head}
        <div class="media-stage">
          <div class="media-card">
            <div style="display:flex;align-items:center;gap:12px">
              <div class="empty-state__icon"><i data-lucide="${iconFor(obj)}"></i></div>
              <div>
                <div style="font-weight:600">${escapeHtml(obj.key.split("/").pop())}</div>
                <div class="secondary" style="font-size:var(--text-label)">${obj.kind === "video" ? "Streams via presigned HTTP Range URL." : "Binary archive — download to inspect locally."}</div>
              </div>
            </div>
            <dl class="meta-kv">
              <dt>S3 URI</dt><dd class="mono">s3://crm--${escapeHtml(activeBucket)}/${escapeHtml(obj.key)}</dd>
              <dt>MIME type</dt><dd class="mono">${escapeHtml(obj.mime)}</dd>
              <dt>Size</dt><dd class="num">${formatBytes(obj.size)}</dd>
              <dt>ETag</dt><dd class="mono">${escapeHtml(obj.etag)}</dd>
              <dt>Modified</dt><dd>${escapeHtml(obj.lastModified)}</dd>
            </dl>
          </div>
        </div>
      `;
    }

    host.querySelector("#btn-prev-presign")?.addEventListener("click", () => openPresignModal(obj.key));
    host.querySelector("#btn-prev-dl")?.addEventListener("click", () => showToast(`Downloading ${obj.key} via presigned ?download=1`));
  };

  const openPresignModal = (key) => {
    const root = document.getElementById("modal-root");
    let method = "GET";
    let ttl = "900";
    const render = () => {
      const url = `http://localhost:8080/v1/apps/crm/blobs/${activeBucket}/${key}?tenant=t_9k4m2p7q&method=${method}&exp=1796909900&sig=8c91a4f02d...`;
      root.innerHTML = `
        <div class="modal-backdrop">
          <div class="modal-card">
            <div class="modal-head">
              <b>Generate presigned URL</b>
              <button type="button" class="btn btn--ghost btn--icon btn--sm" id="p-close"><i data-lucide="x"></i></button>
            </div>
            <div class="modal-body">
              <div class="mono secondary" style="font-size:12px">${escapeHtml(activeBucket)}/${escapeHtml(key)}</div>
              <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
                <div class="field">
                  <label for="p-method">Method</label>
                  <select id="p-method" class="select">
                    <option value="GET" ${method === "GET" ? "selected" : ""}>GET (download)</option>
                    <option value="PUT" ${method === "PUT" ? "selected" : ""}>PUT (replace)</option>
                  </select>
                </div>
                <div class="field">
                  <label for="p-ttl">Expires in</label>
                  <select id="p-ttl" class="select">
                    <option value="900" ${ttl === "900" ? "selected" : ""}>15 minutes</option>
                    <option value="3600" ${ttl === "3600" ? "selected" : ""}>1 hour</option>
                    <option value="86400" ${ttl === "86400" ? "selected" : ""}>24 hours</option>
                  </select>
                </div>
              </div>
              <div class="field">
                <label>Signed URL</label>
                <textarea class="textarea mono" readonly style="font-size:11.5px;min-height:68px">${escapeHtml(url)}</textarea>
              </div>
            </div>
            <div class="modal-foot">
              <button type="button" class="btn btn--sm" id="p-cancel">Close</button>
              <button type="button" class="btn btn--primary btn--sm" id="p-copy"><i data-lucide="copy"></i>Copy link</button>
            </div>
          </div>
        </div>`;
      refreshIcons();
      const close = () => (root.innerHTML = "");
      root.querySelector("#p-close").addEventListener("click", close);
      root.querySelector("#p-cancel").addEventListener("click", close);
      root.querySelector("#p-method").addEventListener("change", (e) => {
        method = e.target.value;
        render();
      });
      root.querySelector("#p-ttl").addEventListener("change", (e) => {
        ttl = e.target.value;
        render();
      });
      root.querySelector("#p-copy").addEventListener("click", () => {
        showToast("Copied presigned URL to clipboard");
        close();
      });
    };
    render();
  };

  document.getElementById("blob-search").addEventListener("input", (e) => {
    filterText = e.target.value;
    renderCenter();
    refreshIcons();
  });
  document.getElementById("btn-copy-s3").addEventListener("click", () => {
    showToast(`Copied s3://crm--${activeBucket}/${prefix}`);
  });
  document.getElementById("btn-blob-upload").addEventListener("click", () => {
    showToast(`Uploads objects into ${activeBucket}/${prefix}`);
  });

  const renderAll = () => {
    renderBuckets();
    renderCrumbs();
    renderCenter();
    renderPreview();
    refreshIcons();
  };

  renderAll();
  if (stateParam === "presign-modal" && selectedKey) {
    openPresignModal(selectedKey);
  }
});
