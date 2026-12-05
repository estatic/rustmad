// Print view: route sheet + map pages with a UTM grid. Each page is drawn by one
// MapLibre map, saved as an image, then the map is removed (browsers allow few WebGL
// contexts at once). `document.body.dataset.ready = "1"` when everything is drawn.

const root = document.getElementById("maps-print");
const T = JSON.parse(root.dataset.texts || "{}");
const LANG = root.dataset.lang || "en";
const $ = (id) => document.getElementById(id);

function el(tag, text, cls) {
  const e = document.createElement(tag);
  if (text !== undefined) e.textContent = text;
  if (cls) e.className = cls;
  return e;
}

function duration(s) {
  if (s >= 3600) return `${Math.floor(s / 3600)} ${T.print_h} ${String(Math.round((s % 3600) / 60)).padStart(2, "0")} ${T.print_min}`;
  return `${Math.max(1, Math.round(s / 60))} ${T.print_min}`;
}

function table(head, rows) {
  const t = el("table");
  const tr = el("tr");
  head.forEach((h) => tr.append(el("th", h)));
  t.append(tr);
  rows.forEach((r) => {
    const row = el("tr");
    r.forEach((c, i) => row.append(el("td", String(c), i === 0 || typeof c === "number" ? "n" : "")));
    t.append(row);
  });
  return t;
}

function absolute(v) {
  if (typeof v === "string" && v.startsWith("/c/maps/")) return location.origin + v;
  if (Array.isArray(v)) return v.map(absolute);
  if (v && typeof v === "object") for (const k of Object.keys(v)) v[k] = absolute(v[k]);
  return v;
}

async function drawPage(maplibregl, style, page, route, step, holder) {
  const box = el("div");
  // 180 × 250 mm at 96 dpi.
  box.style.cssText = "width:680px;height:945px;position:absolute;left:-10000px;top:0";
  document.body.append(box);
  const grid = await fetch(`/c/maps/public/grid?bbox=${page.bbox.join(",")}&step=${step}`).then((r) => r.json());
  const map = new maplibregl.Map({
    container: box,
    style: JSON.parse(JSON.stringify(style)),
    bounds: [[page.bbox[0], page.bbox[1]], [page.bbox[2], page.bbox[3]]],
    interactive: false,
    attributionControl: false,
    preserveDrawingBuffer: true,
    fadeDuration: 0,
  });
  await new Promise((ok) => map.once("load", ok));
  map.addSource("grid", { type: "geojson", data: grid });
  map.addLayer({ id: "grid", type: "line", source: "grid", paint: { "line-color": "#0044cc", "line-width": 0.8 } });
  map.addLayer({
    id: "grid-labels",
    type: "symbol",
    source: "grid",
    layout: { "symbol-placement": "line", "text-field": ["get", "label"], "text-font": ["noto_sans_regular"], "text-size": 11 },
    paint: { "text-color": "#0044cc", "text-halo-color": "#fff", "text-halo-width": 1.5 },
  });
  map.addSource("route", { type: "geojson", data: { type: "Feature", geometry: route, properties: {} } });
  map.addLayer({ id: "route", type: "line", source: "route", paint: { "line-color": "#d00", "line-width": 4, "line-opacity": 0.8 } });
  await new Promise((ok) => map.once("idle", ok));
  const img = el("img");
  img.src = map.getCanvas().toDataURL("image/png");
  img.alt = `${T.print_page} ${page.number}`;
  holder.append(img);
  map.remove();
  box.remove();
}

async function main() {
  const q = JSON.parse(new URLSearchParams(location.search).get("q") || "{}");
  if (!q.points || q.points.length < 2) {
    $("print-status").textContent = T.print_no_route;
    return;
  }
  const r = await fetch("/c/maps/api/route/sheet", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(q),
  });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) {
    $("print-status").textContent = v.error || r.status;
    return;
  }
  const s = v.sheet;
  const sheet = $("print-sheet");
  sheet.append(el("h2", T.print_title));
  sheet.append(el("p", `${T.print_total}: ${(s.route.length_m / 1000).toFixed(1)} ${T.print_km}, ${duration(s.route.time_s)} · 1:${v.scale.toLocaleString(LANG)}`));
  sheet.append(el("h3", T.print_legs));
  sheet.append(
    table(
      [T.print_km, T.print_road, T.print_length, T.print_bearing, T.print_time],
      s.legs.map((l) => [l.start_km.toFixed(1), l.road || T.unnamed, `${(l.length_m / 1000).toFixed(1)} ${T.print_km}`, `${Math.round(l.bearing)}°`, duration(l.time_s)]),
    ),
  );
  if (s.chokepoints.length) {
    sheet.append(el("h3", T.print_chokepoints));
    sheet.append(
      table(
        ["#", T.print_road, T.print_length, ""],
        s.chokepoints.map((c, i) => {
          let fb = c.fallback_checked ? T.no_way_around : T.not_checked;
          if (c.fallback) fb = `${T.way_around}: +${(c.fallback.extra_m / 1000).toFixed(1)} ${T.print_km}, +${duration(Math.max(0, c.fallback.extra_s))}`;
          return [i + 1, `${T["kind_" + c.kind] || c.kind}: ${c.name || T.unnamed}`, `${c.length_m} m`, fb];
        }),
      ),
    );
  }
  // Library articles on the way (core geo index).
  const line = s.route.geometry.coordinates;
  const step = Math.max(1, Math.ceil(line.length / 5000));
  const thinLine = line.filter((_, i) => i % step === 0).concat([line[line.length - 1]]);
  const ar = await fetch("/geo/along", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ line: thinLine, radius_m: 3000, limit: 200 }),
  }).catch(() => null);
  const articles = ar && ar.ok ? await ar.json() : [];
  if (articles.length) {
    sheet.append(el("h3", T.print_articles));
    sheet.append(table([T.print_km, "", ""], articles.map((a) => [a.at_km.toFixed(1), a.title, a.book])));
  }
  if (s.places.length) {
    sheet.append(el("h3", T.print_places));
    sheet.append(table([T.print_km, "", ""], s.places.map((p) => [p.at_km.toFixed(1), p.name, p.population.toLocaleString(LANG)])));
  }
  // Map pages.
  const maplibregl = await import("/c/maps/public/assets/maplibre/maplibre-gl.mjs");
  maplibregl.setWorkerUrl(location.origin + "/c/maps/public/assets/maplibre/maplibre-gl-worker.mjs");
  const style = absolute(await fetch(`/c/maps/public/style/light?lang=${encodeURIComponent(LANG)}`).then((x) => x.json()));
  const holder = $("print-pages");
  for (const page of v.pages) {
    const div = el("div", undefined, "print-page");
    div.append(el("h3", `${T.print_page} ${page.number}/${v.pages.length} · SW ${page.mgrs_sw} · NE ${page.mgrs_ne}`));
    holder.append(div);
    $("print-status").textContent = `${T.print_loading} ${page.number}/${v.pages.length}`;
    await drawPage(maplibregl, style, page, s.route.geometry, v.grid_step_m, div);
  }
  $("print-status").textContent = "";
  $("print-go").disabled = false;
  $("print-go").addEventListener("click", () => window.print());
  document.body.dataset.ready = "1";
}

main();
