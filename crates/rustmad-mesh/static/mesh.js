// Mesh BBS page: node status, settings form, request journal.
// Loaded as a module from /c/mesh/static/mesh.js (no inline scripts: CSP script-src 'self').

const root = document.getElementById("mesh");
const T = JSON.parse(root.dataset.texts || "{}");
const API = "/c/mesh/api";
const NUMS = ["per_node_interval_secs", "packets_per_min", "max_packets", "packet_gap_secs", "packet_bytes", "session_ttl_secs", "log_days"];
let known = [];

function el(tag, text) {
  const e = document.createElement(tag);
  if (text != null) e.textContent = text;
  return e;
}

async function json(path, opts) {
  const r = await fetch(API + path, opts);
  if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.status);
  return r.json();
}

async function loadStatus() {
  const dl = document.getElementById("mesh-status");
  let s;
  try { s = await json("/status"); } catch (_) { return; }
  known = s.nodes || [];
  dl.textContent = "";
  const row = (k, v) => { dl.append(el("dt", k), el("dd", v)); };
  row(T.h_status, s.link === "up" ? T.link_up : T.link_down + (s.error ? ": " + s.error : ""));
  if (s.node) row(s.node.num, `${s.node.long_name} (${s.node.short_name}) ${s.node.firmware}`);
  row(T.enabled, s.enabled ? "✓" : "—");
}

function field(form, name, input) {
  const label = el("label", T[name] || name);
  label.htmlFor = "mesh-" + name;
  input.id = "mesh-" + name;
  input.name = name;
  form.append(label, input);
}

async function loadSettings() {
  const form = document.getElementById("mesh-settings");
  const s = await json("/settings");
  form.textContent = "";
  const on = el("input"); on.type = "checkbox"; on.checked = s.enabled;
  field(form, "enabled", on);
  const mode = el("select");
  for (const m of ["allowlist", "open"]) {
    const o = el("option", T["mode_" + m]); o.value = m; o.selected = s.mode === m; mode.append(o);
  }
  field(form, "mode", mode);
  const allow = el("textarea"); allow.value = s.allow.join("\n");
  field(form, "allow", allow);
  // The node database can hold hundreds of nodes: a filter and a scrolled box.
  if (known.length) {
    const find = el("input"); find.type = "search"; find.id = "mesh-known-filter";
    find.placeholder = T.filter || ""; find.setAttribute("aria-label", T.filter || "");
    const pick = el("div"); pick.className = "known";
    const draw = () => {
      const q = find.value.trim().toLowerCase();
      pick.textContent = "";
      for (const n of known) {
        const text = `${n.num} ${n.long_name} ${n.short_name}`;
        if (q && !text.toLowerCase().includes(q)) continue;
        const b = el("button", `${T.add} ${n.num} ${n.long_name}`); b.type = "button";
        b.onclick = () => { if (!allow.value.includes(n.num)) allow.value = (allow.value.trim() + "\n" + n.num).trim(); };
        pick.append(b);
      }
    };
    find.oninput = draw;
    draw();
    const box = el("div"); box.append(find, pick);
    form.append(el("span", `${T.known} (${known.length})`), box);
  }
  for (const k of NUMS) {
    const i = el("input"); i.type = "number"; i.min = "1"; i.value = s[k]; field(form, k, i);
  }
  // Save stays in view at the bottom of the screen (sticky), with a note while the BBS is off.
  const msg = el("span");
  const save = el("button", T.save); save.type = "submit";
  const off = el("span", T.disabled_hint); off.hidden = on.checked;
  on.onchange = () => { off.hidden = on.checked; };
  const bar = el("div"); bar.className = "mesh-save"; bar.append(save, msg, off);
  form.append(bar);
  form.onsubmit = async (ev) => {
    ev.preventDefault();
    const body = {
      enabled: on.checked,
      mode: mode.value,
      allow: allow.value.split(/\s+/).filter(Boolean),
    };
    for (const k of NUMS) body[k] = Number(form.elements[k].value);
    try {
      await json("/settings", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
      msg.textContent = T.saved;
      loadStatus();
    } catch (e) {
      msg.textContent = String(e.message || e);
    }
  };
}

async function loadJournal() {
  const body = document.querySelector("#mesh-journal tbody");
  let rows = [];
  try { rows = await json("/journal?n=50"); } catch (_) { return; }
  body.textContent = "";
  for (const e of rows.reverse()) {
    const tr = el("tr");
    const outcome = typeof e.outcome === "string" ? e.outcome : Object.entries(e.outcome).flat().join(": ");
    tr.append(
      el("td", new Date(e.ts * 1000).toLocaleString()),
      el("td", e.from + (e.allowed ? " ✓" : "")),
      el("td", e.command),
      el("td", outcome),
      el("td", String(e.packets)),
    );
    body.append(tr);
  }
}

await loadStatus();
await loadSettings();
await loadJournal();
setInterval(() => { loadStatus(); loadJournal(); }, 10000);
