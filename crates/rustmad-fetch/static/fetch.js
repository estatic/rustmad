// Downloads page: the queue table, refreshed by events; cancel buttons.
// Loaded as a module from /c/fetch/static/fetch.js (no inline scripts: CSP script-src 'self').

const root = document.getElementById("fetch");
const T = JSON.parse(root.dataset.texts || "{}");
const API = "/c/fetch/api";
const body = document.querySelector("#fetch-queue tbody");
let progress = {}; // ref → latest progress event

function human(b) {
  if (b >= 1e9) return (b / 1e9).toFixed(1) + " GB";
  if (b >= 1e6) return (b / 1e6).toFixed(1) + " MB";
  return Math.max(0, Math.round(b / 1e3)) + " KB";
}

function duration(s) {
  if (s == null) return "";
  if (s >= 3600) return Math.floor(s / 3600) + " h " + Math.round((s % 3600) / 60) + " min";
  if (s >= 60) return Math.round(s / 60) + " min";
  return s + " s";
}

function cell(text) {
  const td = document.createElement("td");
  td.textContent = text;
  return td;
}

async function load() {
  let tasks = [];
  try {
    const r = await fetch(API + "/queue");
    if (r.ok) tasks = await r.json();
  } catch (_) {
    return;
  }
  body.textContent = "";
  if (!tasks.length) {
    const tr = document.createElement("tr");
    const td = cell(T.empty);
    td.colSpan = 5;
    tr.append(td);
    body.append(tr);
    return;
  }
  // Active first, then the latest finished.
  const active = tasks.filter((t) => ["queued", "running", "turn"].includes(t.state));
  const done = tasks.filter((t) => !active.includes(t)).reverse().slice(0, 30);
  [...active, ...done].forEach((t) => {
    const tr = document.createElement("tr");
    const st = cell(T["state_" + t.state] || t.state);
    if (t.state === "failed") {
      st.className = "fetch-failed";
      st.title = t.reason || "";
      st.textContent += t.reason ? `: ${t.reason}` : "";
    }
    const p = progress[t.requester + "/" + t.ref];
    const doneB = p ? p.done : t.done;
    const total = p ? p.total : t.total;
    const pc = document.createElement("td");
    if (t.state === "running" || t.state === "turn") {
      const bar = document.createElement("progress");
      bar.max = 100;
      bar.value = total ? (doneB * 100) / total : 0;
      const eta = p && p.eta_secs != null ? `, ${duration(p.eta_secs)} ${T.left}` : "";
      pc.append(bar, ` ${human(doneB)}${total ? " / " + human(total) : ""}${eta}`);
    } else if (t.state === "done") {
      pc.textContent = human(t.done);
    }
    const act = document.createElement("td");
    if (["queued", "running", "turn"].includes(t.state)) {
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = T.cancel;
      b.addEventListener("click", async () => {
        await fetch(`${API}/tasks/${t.id}`, { method: "DELETE" }).catch(() => {});
        load();
      });
      act.append(b);
    }
    tr.append(cell(t.label), cell(t.requester), st, pc, act);
    body.append(tr);
  });
}

try {
  const ev = new EventSource("/c/fetch/events");
  ev.addEventListener("progress", (m) => {
    const d = JSON.parse(m.data).data;
    progress[d.requester + "/" + d.ref] = d;
    load();
  });
  ev.addEventListener("queue", () => load());
} catch (_) {
  // No events: the timer below keeps the table fresh.
}
setInterval(load, 10000);
load();
