// Maps page: region tree, estimate, download with a progress bar, offline map.
// Loaded as a module from /c/maps/static/maps.js (no inline scripts: CSP script-src 'self').

const root = document.getElementById("maps");
const T = JSON.parse(root.dataset.texts || "{}");
const LANG = root.dataset.lang || "en";
const API = "/c/maps/api";
const $ = (id) => document.getElementById(id);

function human(b) {
  if (b >= 1e9) return (b / 1e9).toFixed(1) + " GB";
  if (b >= 1e6) return (b / 1e6).toFixed(1) + " MB";
  return Math.max(1, Math.round(b / 1e3)) + " KB";
}

function duration(s) {
  if (s == null) return "";
  if (s >= 3600) return Math.floor(s / 3600) + " h " + Math.round((s % 3600) / 60) + " min";
  if (s >= 60) return Math.round(s / 60) + " min";
  return s + " s";
}

async function api(method, path, body) {
  const r = await fetch(API + path, {
    method,
    headers: body ? { "Content-Type": "application/json" } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await r.text();
  const data = text ? JSON.parse(text) : {};
  if (!r.ok) throw new Error(data.error || r.status);
  return data;
}

// --- Region tree ---

let selected = new Set();

function node(n) {
  const id = "r-" + n.id.replace(/[^a-z0-9]/g, "_");
  const box = document.createElement("input");
  box.type = "checkbox";
  box.id = id;
  box.value = n.id;
  box.checked = selected.has(n.id);
  box.addEventListener("change", () => {
    if (box.checked) selected.add(n.id);
    else selected.delete(n.id);
    estimate();
  });
  const label = document.createElement("label");
  label.htmlFor = id;
  label.textContent = n.name;
  if (!n.children.length) {
    const li = document.createElement("li");
    li.append(box, " ", label);
    return li;
  }
  const d = document.createElement("details");
  const s = document.createElement("summary");
  s.append(box, " ", label);
  const ul = document.createElement("ul");
  n.children.forEach((c) => ul.append(node(c)));
  d.append(s, ul);
  const li = document.createElement("li");
  li.append(d);
  return li;
}

async function loadCatalog() {
  const [cat, sel] = await Promise.all([api("GET", "/catalog"), api("GET", "/selection")]);
  selected = new Set(sel.regions);
  $("maps-zoom").value = String(sel.max_zoom);
  const tree = $("maps-tree");
  tree.textContent = "";
  if (cat.refresh && cat.refresh.state === "running") {
    $("maps-note").textContent = T.refreshing;
    setTimeout(loadCatalog, 3000);
  } else if (cat.refresh && cat.refresh.state === "failed") {
    $("maps-note").textContent = cat.refresh.reason;
  } else {
    $("maps-note").textContent = cat.regions_total ? "" : T.no_catalog;
  }
  const ul = document.createElement("ul");
  cat.tree.forEach((n) => ul.append(node(n)));
  tree.append(ul);
  estimate();
}

function selection() {
  return { regions: [...selected], max_zoom: Number($("maps-zoom").value) };
}

async function estimate() {
  const out = $("maps-estimate");
  if (!selected.size) {
    out.textContent = "";
    return null;
  }
  try {
    const e = await api("POST", "/estimate", selection());
    out.textContent = `${T.estimate}: ${human(e.bytes)} (${T.free} ${human(e.free)})`;
    return e;
  } catch (err) {
    out.textContent = err.message;
    return null;
  }
}

$("maps-zoom").addEventListener("change", estimate);

$("maps-refresh").addEventListener("click", async () => {
  try {
    await api("POST", "/catalog/refresh");
  } catch (err) {
    $("maps-note").textContent = err.message;
  }
  loadCatalog();
});

$("maps-download").addEventListener("click", async () => {
  const e = await estimate();
  if (!e) return;
  if (!window.confirm(`${T.confirm} ${human(e.bytes)}`)) return;
  try {
    await api("PUT", "/selection", selection());
    await api("POST", "/download", { confirm: true });
  } catch (err) {
    $("maps-estimate").textContent = err.message;
  }
  pollState();
});

$("maps-resume").addEventListener("click", async () => {
  try {
    await api("POST", "/resume", {});
  } catch (err) {
    $("maps-estimate").textContent = err.message;
  }
  pollState();
});

// --- Progress ---

function showProgress(state, p, reason) {
  const bar = $("maps-progress").querySelector("progress");
  const text = $("maps-progress").querySelector("span");
  bar.value = p ? p.percent : 0;
  $("maps-resume").hidden = !(state === "interrupted" || state === "failed");
  $("maps-download").disabled = state === "running";
  if (state === "running" && p) {
    const eta = p.eta_secs != null ? `, ${duration(p.eta_secs)} ${T.left}` : "";
    text.textContent = `${T.state_running}: ${p.regions_done}/${p.regions_total}, ${Math.floor(p.percent)} %${eta}`;
  } else if (state === "failed") {
    text.textContent = `${T.state_failed} ${reason || ""}`;
  } else {
    text.textContent = T["state_" + state] || "";
  }
}

async function pollState() {
  try {
    const s = await api("GET", "/state");
    showProgress(s.state, s.progress, s.reason);
    if (s.state === "done") reloadTiles();
    if (s.state === "running") setTimeout(pollState, 5000);
  } catch (_) {
    setTimeout(pollState, 10000);
  }
}

try {
  const ev = new EventSource("/c/maps/events");
  ev.addEventListener("progress", (m) => showProgress("running", JSON.parse(m.data).data));
  ev.addEventListener("done", () => pollState());
  ev.addEventListener("failed", () => pollState());
} catch (_) {
  // No events: the poll above keeps the bar up to date.
}

// --- Map ---

let map = null;

function absolute(v) {
  if (typeof v === "string" && v.startsWith("/c/maps/")) return location.origin + v;
  if (Array.isArray(v)) return v.map(absolute);
  if (v && typeof v === "object") {
    for (const k of Object.keys(v)) v[k] = absolute(v[k]);
  }
  return v;
}

function reloadTiles() {
  if (map) map.getSource && Object.keys(map.getStyle().sources).forEach((id) => {
    const src = map.getSource(id);
    if (src && src.reload) src.reload();
  });
}

async function startMap() {
  let maplibregl;
  try {
    maplibregl = await import("/c/maps/public/assets/maplibre/maplibre-gl.mjs");
    maplibregl.setWorkerUrl(location.origin + "/c/maps/public/assets/maplibre/maplibre-gl-worker.mjs");
    const r = await fetch(`/c/maps/public/style/dark?lang=${encodeURIComponent(LANG)}`);
    if (!r.ok) throw new Error("style");
    const style = absolute(await r.json());
    // hash: the view is kept in the address (#zoom/lat/lon), so a reload or a link keeps it.
    map = new maplibregl.Map({ container: "map", style, center: [10, 50], zoom: 3, hash: true, attributionControl: false });
    map.addControl(new maplibregl.NavigationControl());
    map.addControl(new maplibregl.AttributionControl({ customAttribution: "© OpenStreetMap contributors, VersaTiles" }));
  } catch (_) {
    $("map").textContent = T.no_assets;
  }
}

loadCatalog();
pollState();
startMap();
