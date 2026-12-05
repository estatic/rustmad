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
  if (!r.ok) {
    const err = new Error(data.error || r.status);
    err.status = r.status;
    throw err;
  }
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
  $("maps-routing").checked = !!sel.routing;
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
  return {
    regions: [...selected],
    max_zoom: Number($("maps-zoom").value),
    routing: $("maps-routing").checked,
  };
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
    // A running job takes new regions, not a new zoom.
    $("maps-estimate").textContent = err.status === 409 ? T.zoom_busy : err.message;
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

let phase = "";
let waiting = "";

function showProgress(state, p, reason) {
  const bar = $("maps-progress").querySelector("progress");
  const text = $("maps-progress").querySelector("span");
  bar.value = p ? p.percent : 0;
  $("maps-resume").hidden = !(state === "interrupted" || state === "failed");
  if (state === "running" && p) {
    const eta = p.eta_secs != null ? `, ${duration(p.eta_secs)} ${T.left}` : "";
    const ph = phase ? ` (${T["phase_" + phase] || phase})` : "";
    const w = waiting ? `. ${T["wait_" + waiting] || waiting}` : "";
    text.textContent = `${T.state_running}${ph}: ${p.regions_done}/${p.regions_total}, ${Math.floor(p.percent)} %${eta}${w}`;
  } else if (state === "failed") {
    text.textContent = `${T.state_failed} ${reason || ""}`;
  } else {
    text.textContent = T["state_" + state] || "";
  }
}

async function pollState() {
  try {
    const s = await api("GET", "/state");
    phase = s.phase || "";
    waiting = s.waiting || "";
    showProgress(s.state, s.progress, s.reason);
    if (s.state === "done") reloadTiles();
    if (s.state === "running") setTimeout(pollState, 5000);
  } catch (_) {
    setTimeout(pollState, 10000);
  }
}

try {
  const ev = new EventSource("/c/maps/events");
  ev.addEventListener("progress", (m) => {
    const d = JSON.parse(m.data).data;
    phase = d.phase || phase;
    showProgress("running", d);
  });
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
    maplib = maplibregl;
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

// --- Route: an editable list of points; the route is built by the Build button.

let points = []; // {lon, lat, name}
let markers = [];
let maplib = null;
let built = false; // the drawn route matches the points, settings and blockages
let lastInfo = "";

function settings() {
  const s = {};
  document.querySelectorAll("#maps-route-settings select[data-key]").forEach((x) => (s[x.dataset.key] = x.value));
  return s;
}

const coords = () => points.map((p) => [p.lon, p.lat]);
const pointName = (p) => p.name || `${p.lat.toFixed(4)}, ${p.lon.toFixed(4)}`;

function drawRoute(coords) {
  if (!map) return;
  const data = { type: "Feature", geometry: { type: "LineString", coordinates: coords }, properties: {} };
  if (map.getSource("route")) {
    map.getSource("route").setData(data);
    return;
  }
  map.addSource("route", { type: "geojson", data });
  map.addLayer({
    id: "route",
    type: "line",
    source: "route",
    layout: { "line-join": "round", "line-cap": "round" },
    paint: { "line-color": "#33ff66", "line-width": 5, "line-opacity": 0.85 },
  });
}

function routeOpacity(o) {
  if (map && map.getLayer("route")) map.setPaintProperty("route", "line-opacity", o);
}

// A change after Build: the line stays, faded, and the result line says so.
function stale() {
  if (!built) return;
  built = false;
  $("maps-review").disabled = true;
  reviewClear();
  routeOpacity(0.3);
  const info = $("maps-route-info");
  info.classList.add("maps-stale");
  info.textContent = `${lastInfo} — ${T.route_stale}`;
}

function button(text, title, onClick) {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = text;
  b.title = title;
  b.setAttribute("aria-label", title);
  b.addEventListener("click", onClick);
  return b;
}

function renderPoints() {
  markers.forEach((m) => m.remove());
  markers = [];
  const ol = $("maps-points");
  ol.textContent = "";
  if (!points.length) {
    const li = document.createElement("li");
    li.className = "maps-hint";
    li.textContent = T.points_none;
    ol.append(li);
  }
  points.forEach((p, i) => {
    const li = document.createElement("li");
    const name = document.createElement("span");
    name.textContent = pointName(p);
    li.append(
      name,
      " ",
      button("↑", T.point_up, () => movePoint(i, -1)),
      button("↓", T.point_down, () => movePoint(i, 1)),
      button("✕", T.point_remove, () => removePoint(i)),
    );
    ol.append(li);
    if (!map || !maplib) return;
    const el = document.createElement("div");
    el.className = "maps-marker";
    el.textContent = String(i + 1);
    const m = new maplib.Marker({ element: el, draggable: true }).setLngLat([p.lon, p.lat]).addTo(map);
    m.on("dragend", () => {
      const ll = m.getLngLat();
      points[i] = { lon: ll.lng, lat: ll.lat, name: "" };
      renderPoints();
      stale();
    });
    markers.push(m);
  });
}

function movePoint(i, d) {
  const j = i + d;
  if (j < 0 || j >= points.length) return;
  [points[i], points[j]] = [points[j], points[i]];
  renderPoints();
  stale();
}

function removePoint(i) {
  points.splice(i, 1);
  renderPoints();
  stale();
}

function addPoint(lngLat, name) {
  points.push({ lon: lngLat.lng, lat: lngLat.lat, name: name || "" });
  renderPoints();
  stale();
}

function routeError(status, v) {
  if (v.point != null) return T.point_far.replace("{n}", String(v.point + 1));
  if (v.code === "not_connected") return T.route_not_connected;
  if (status === 503) return T.route_not_ready;
  if (status === 404) return T.route_none;
  return v.error || String(status);
}

async function route() {
  const info = $("maps-route-info");
  info.classList.remove("maps-stale");
  built = false;
  $("maps-review").disabled = true;
  reviewClear();
  if (points.length < 2) {
    drawRoute([]);
    lastRoute = [];
    info.textContent = points.length ? T.print_no_route : "";
    showArticles();
    return;
  }
  const r = await fetch(API + "/route", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ points: coords(), settings: settings() }),
  });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) {
    drawRoute([]);
    lastRoute = [];
    info.textContent = routeError(r.status, v);
    showArticles();
    return;
  }
  drawRoute(v.geometry.coordinates);
  routeOpacity(0.85);
  built = true;
  $("maps-review").disabled = false;
  lastRoute = v.geometry.coordinates;
  const km = (v.length_m / 1000).toFixed(v.length_m < 10000 ? 1 : 0);
  lastInfo = `${km} km, ${duration(v.time_s)}; ${T.bridges} ${v.bridges}, ${T.tunnels} ${v.tunnels}, ${T.ferries} ${v.ferries}`;
  info.textContent = lastInfo;
  showArticles();
}

$("maps-route-build").addEventListener("click", route);

// --- Review with AI (core POST /maps/review): the proposal is drawn beside the route;
// nothing changes before Accept.

let reviewAbort = null;
let reviewProposal = null;

function drawReview(coords) {
  if (!map) return;
  const data = { type: "Feature", geometry: { type: "LineString", coordinates: coords }, properties: {} };
  if (map.getSource("review-route")) {
    map.getSource("review-route").setData(data);
    return;
  }
  map.addSource("review-route", { type: "geojson", data });
  map.addLayer({
    id: "review-route",
    type: "line",
    source: "review-route",
    layout: { "line-join": "round", "line-cap": "round" },
    paint: { "line-color": "#ffb000", "line-width": 4, "line-opacity": 0.9, "line-dasharray": [2, 1.5] },
  });
}

function reviewClear() {
  if (reviewAbort) reviewAbort.abort();
  reviewAbort = null;
  reviewProposal = null;
  drawReview([]);
  const box = $("maps-review-result");
  box.hidden = true;
  box.textContent = "";
  $("maps-review-status").textContent = "";
}

// Settings the proposal changes: "people: strong → forbid".
function settingsDiff(cur, prop) {
  return Object.keys(prop || {})
    .filter((k) => (cur[k] || "allow") !== prop[k])
    .map((k) => `${k}: ${cur[k] || "allow"} → ${prop[k]}`);
}

function reviewTable(old, neu, changes) {
  const t = document.createElement("table");
  t.className = "maps-review-table";
  const head = t.insertRow();
  ["", T.review_col_old, T.review_col_new].forEach((h) => {
    const th = document.createElement("th");
    th.textContent = h;
    head.appendChild(th);
  });
  const sum = (o) => Object.values(o || {}).reduce((a, b) => a + b, 0);
  const rows = [
    [T.review_time, (a) => duration(Math.round(a.totals.time_min * 60))],
    [T.review_length, (a) => `${a.totals.length_km.toFixed(1)} km`],
    [T.review_people_km, (a) => a.totals.people_km.toFixed(1)],
    [T.review_violations, (a) => `${(a.totals.violation_km || 0).toFixed(1)} km`],
    [T.review_chokepoints, (a) => String(sum(a.totals.chokepoints))],
    [T.review_towns, (a) => (a.towns || []).map((h) => h.name).join(", ") || "—"],
  ];
  rows.forEach(([label, f]) => {
    const r = t.insertRow();
    r.insertCell().textContent = label;
    r.insertCell().textContent = f(old);
    r.insertCell().textContent = neu ? f(neu) : "—";
  });
  if (changes && changes.length) {
    const r = t.insertRow();
    r.insertCell().textContent = T.review_settings;
    r.insertCell().textContent = "";
    r.insertCell().textContent = changes.join("; ");
  }
  return t;
}

function reviewAccept() {
  const p = reviewProposal;
  if (!p) return;
  const named = (lon, lat) => points.find((q) => Math.abs(q.lon - lon) < 1e-6 && Math.abs(q.lat - lat) < 1e-6);
  points = p.points.map(([lon, lat]) => ({ lon, lat, name: (named(lon, lat) || {}).name || "" }));
  document.querySelectorAll("#maps-route-settings select[data-key]").forEach((x) => {
    if (p.settings && p.settings[x.dataset.key]) x.value = p.settings[x.dataset.key];
  });
  reviewClear();
  renderPoints();
  route();
}

async function review() {
  if (!built || points.length < 2) return;
  reviewClear();
  const status = $("maps-review-status");
  status.textContent = T.review_wait + " ";
  status.appendChild(button(T.review_cancel, T.review_cancel, () => reviewClear()));
  const ctl = new AbortController();
  reviewAbort = ctl;
  $("maps-review").disabled = true;
  let r, v;
  try {
    r = await fetch("/maps/review", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ points: coords(), settings: settings(), wish: $("maps-review-wish").value }),
      signal: ctl.signal,
    });
    v = await r.json().catch(() => ({}));
  } catch (e) {
    if (reviewAbort === ctl) status.textContent = String(e);
    $("maps-review").disabled = !built;
    return;
  }
  if (reviewAbort !== ctl) return;
  reviewAbort = null;
  $("maps-review").disabled = !built;
  if (!r.ok) {
    status.textContent = v.error || String(r.status);
    return;
  }
  status.textContent = T["review_" + v.verdict] || v.verdict;
  const box = $("maps-review-result");
  const changes = v.proposal && v.new ? settingsDiff(settings(), v.proposal.settings) : [];
  box.appendChild(reviewTable(v.old, v.new, changes));
  if (v.why && v.why.length) {
    const h = document.createElement("p");
    h.className = "maps-hint";
    h.textContent = T.review_notes;
    box.appendChild(h);
    const ul = document.createElement("ul");
    v.why.forEach((w) => {
      const li = document.createElement("li");
      li.textContent = w;
      ul.appendChild(li);
    });
    box.appendChild(ul);
  }
  if (v.proposal && v.new) {
    reviewProposal = v.proposal;
    const g = await fetch(API + "/route", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(v.proposal),
    })
      .then((x) => (x.ok ? x.json() : null))
      .catch(() => null);
    if (g && g.geometry) drawReview(g.geometry.coordinates);
    const p = document.createElement("p");
    const acc = button(T.review_accept, T.review_accept, reviewAccept);
    const dis = button(T.review_discard, T.review_discard, reviewClear);
    p.append(acc, " ", dis);
    box.appendChild(p);
    (v.verdict === "better" ? acc : dis).focus();
  }
  box.hidden = false;
}

$("maps-review").addEventListener("click", review);

// --- Library articles along the route (core geo index; reader links).

let lastRoute = [];

function thin(coords, max) {
  if (coords.length <= max) return coords;
  const step = Math.ceil(coords.length / max);
  const out = coords.filter((_, i) => i % step === 0);
  out.push(coords[coords.length - 1]);
  return out;
}

async function showArticles() {
  const ul = $("maps-articles-list");
  ul.textContent = "";
  const data = { type: "FeatureCollection", features: [] };
  if ($("maps-articles").checked && lastRoute.length > 1) {
    const r = await fetch("/geo/along", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ line: thin(lastRoute, 5000), radius_m: 3000, limit: 100 }),
    });
    const hits = r.ok ? await r.json() : [];
    if (!hits.length) {
      const li = document.createElement("li");
      li.textContent = T.articles_none;
      ul.append(li);
    }
    hits.forEach((h) => {
      data.features.push({ type: "Feature", geometry: { type: "Point", coordinates: [h.lon, h.lat] }, properties: { title: h.title } });
      const li = document.createElement("li");
      const a = document.createElement("a");
      a.href = h.reader;
      a.target = "_blank";
      a.rel = "noopener";
      a.textContent = `${h.at_km.toFixed(0)} km — ${h.title}`;
      li.append(a);
      ul.append(li);
    });
  }
  if (!map) return;
  if (map.getSource("articles")) {
    map.getSource("articles").setData(data);
  } else {
    map.addSource("articles", { type: "geojson", data });
    map.addLayer({ id: "articles", type: "circle", source: "articles", paint: { "circle-radius": 5, "circle-color": "#ffcc00", "circle-stroke-color": "#000", "circle-stroke-width": 1 } });
  }
}

$("maps-articles").addEventListener("change", showArticles);

$("maps-route-clear").addEventListener("click", () => {
  points = [];
  renderPoints();
  built = false;
  lastRoute = [];
  drawRoute([]);
  $("maps-route-info").textContent = "";
  $("maps-report-list").textContent = "";
  showArticles();
});
document.querySelectorAll("#maps-route-settings select[data-key]").forEach((x) => x.addEventListener("change", stale));

// --- Regions dialog (downloads). Esc closes it natively.

$("maps-regions-open").addEventListener("click", () => $("maps-regions-dialog").showModal());
$("maps-regions-close").addEventListener("click", () => $("maps-regions-dialog").close());

// --- People layer: zones around populated places in the view (same circles as "avoid people").

let peopleTimer = null;

async function showPeople() {
  if (!map || !map.isStyleLoaded()) return;
  let zones = [];
  if ($("maps-layer-people").checked) {
    const b = map.getBounds();
    const f = (x) => x.toFixed(3);
    const box = [Math.max(-180, b.getWest()), Math.max(-90, b.getSouth()), Math.min(180, b.getEast()), Math.min(90, b.getNorth())];
    try {
      const r = await fetch(`${API}/people?bbox=${box.map(f).join(",")}`);
      if (r.status === 503) $("maps-route-info").textContent = T.route_not_ready;
      else if (r.ok) zones = await r.json();
    } catch (_) {
      zones = [];
    }
  }
  const data = {
    type: "FeatureCollection",
    features: zones.map((z) => {
      const c = circle(z);
      c.properties = { population: z.population, name: z.name };
      return c;
    }),
  };
  if (map.getSource("people")) {
    map.getSource("people").setData(data);
    return;
  }
  map.addSource("people", { type: "geojson", data });
  map.addLayer(
    {
      id: "people",
      type: "fill",
      source: "people",
      paint: {
        "fill-color": "#ff9933",
        "fill-opacity": ["interpolate", ["linear"], ["get", "population"], 1000, 0.08, 1000000, 0.3],
      },
    },
    map.getLayer("route") ? "route" : undefined,
  );
}

$("maps-layer-people").addEventListener("change", showPeople);

// --- Blockages: right click adds; circles on the map; list with remove.

let blockages = [];

function circle(b) {
  const pts = [];
  for (let i = 0; i <= 32; i++) {
    const a = (i / 32) * 2 * Math.PI;
    const dlat = (b.radius_m / 111320) * Math.sin(a);
    const dlon = ((b.radius_m / 111320) * Math.cos(a)) / Math.cos((b.lat * Math.PI) / 180);
    pts.push([b.lon + dlon, b.lat + dlat]);
  }
  return { type: "Feature", geometry: { type: "Polygon", coordinates: [pts] }, properties: {} };
}

function drawBlockages() {
  if (!map || !map.isStyleLoaded()) return;
  const data = { type: "FeatureCollection", features: blockages.map(circle) };
  if (map.getSource("blockages")) {
    map.getSource("blockages").setData(data);
    return;
  }
  map.addSource("blockages", { type: "geojson", data });
  map.addLayer({ id: "blockages", type: "fill", source: "blockages", paint: { "fill-color": "#ff3333", "fill-opacity": 0.35 } });
}

async function loadBlockages() {
  try {
    blockages = await api("GET", "/blockages");
  } catch (_) {
    blockages = [];
  }
  const ul = $("maps-blockages");
  ul.textContent = "";
  if (!blockages.length) {
    const li = document.createElement("li");
    li.textContent = T.block_none;
    ul.append(li);
  }
  blockages.forEach((b) => {
    const li = document.createElement("li");
    li.textContent = `${b.label || "—"} (${b.radius_m} m) `;
    const del = document.createElement("button");
    del.type = "button";
    del.textContent = T.remove;
    del.addEventListener("click", async () => {
      await api("DELETE", "/blockages/" + encodeURIComponent(b.id)).catch(() => {});
      await loadBlockages();
      stale();
    });
    li.append(del);
    ul.append(li);
  });
  drawBlockages();
}

async function addBlockage(lngLat) {
  const label = window.prompt(T.block_prompt, "");
  if (label === null) return;
  try {
    await api("POST", "/blockages", {
      lat: lngLat.lat,
      lon: lngLat.lng,
      radius_m: Number($("maps-block-radius").value),
      label: label.slice(0, 80),
    });
  } catch (err) {
    $("maps-route-info").textContent = err.message;
  }
  await loadBlockages();
  stale();
}

// --- Place search: a click adds the place as a route point.

let searchTimer = null;
$("maps-place-search").addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(async () => {
    const q = $("maps-place-search").value.trim();
    const ul = $("maps-place-results");
    ul.textContent = "";
    if (q.length < 2) return;
    let hits = [];
    try {
      hits = await api("GET", "/places?limit=8&q=" + encodeURIComponent(q));
    } catch (err) {
      const li = document.createElement("li");
      li.textContent = err.message;
      ul.append(li);
      return;
    }
    hits.forEach((h) => {
      const li = document.createElement("li");
      li.textContent = h.population ? `${h.name} (${h.population.toLocaleString(LANG)})` : h.name;
      li.addEventListener("click", () => {
        if (map) map.flyTo({ center: [h.lon, h.lat], zoom: Math.max(map.getZoom(), 9) });
        addPoint({ lng: h.lon, lat: h.lat }, h.name);
        ul.textContent = "";
        $("maps-place-search").value = "";
      });
      ul.append(li);
    });
  }, 300);
});

// --- Print: the print view gets points, settings and scale in its address.

$("maps-print-open").addEventListener("click", () => {
  const q = { points: coords(), settings: settings(), scale: Number($("maps-print-scale").value) };
  window.open("/c/maps/public/print?q=" + encodeURIComponent(JSON.stringify(q)), "_blank");
});

// --- Chokepoint report.

$("maps-report").addEventListener("click", async () => {
  const ul = $("maps-report-list");
  ul.textContent = "";
  if (points.length < 2) return;
  const r = await fetch(API + "/route/report", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ points: coords(), settings: settings() }),
  });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) {
    const li = document.createElement("li");
    li.textContent = routeError(r.status, v);
    ul.append(li);
    return;
  }
  if (!v.chokepoints.length) {
    const li = document.createElement("li");
    li.textContent = T.report_none;
    ul.append(li);
  }
  v.chokepoints.forEach((c) => {
    const li = document.createElement("li");
    let fb = T.not_checked;
    if (c.fallback) fb = `${T.way_around}: +${(Math.max(0, c.fallback.extra_m) / 1000).toFixed(1)} km, +${duration(Math.max(0, c.fallback.extra_s))}`;
    else if (c.fallback_checked) fb = T.no_way_around;
    li.textContent = `${T["kind_" + c.kind] || c.kind}: ${c.name || "—"} (${c.length_m} m) — ${fb}`;
    li.className = c.fallback_checked && !c.fallback ? "maps-critical" : "";
    li.addEventListener("click", () => map && map.flyTo({ center: [c.lon, c.lat], zoom: 13 }));
    ul.append(li);
  });
});

renderPoints();
loadCatalog();
pollState();
startMap().then(() => {
  if (!map) return;
  map.on("click", (e) => addPoint(e.lngLat));
  map.on("contextmenu", (e) => {
    e.preventDefault();
    addBlockage(e.lngLat);
  });
  map.on("load", drawBlockages);
  map.on("moveend", () => {
    if (!$("maps-layer-people").checked) return;
    clearTimeout(peopleTimer);
    peopleTimer = setTimeout(showPeople, 300);
  });
  renderPoints();
  loadBlockages();
});
