// The "Sync" page: peer, progress, actions, wiki pages to check.
(function () {
  "use strict";
  const API = "/c/sync/api";
  const root = document.getElementById("sync");
  if (!root) return;
  const T = JSON.parse(root.dataset.texts || "{}");
  const $ = (id) => document.getElementById(id);
  const text = (el, s) => { el.textContent = s; };

  async function call(method, path, body) {
    const r = await fetch(API + path, {
      method,
      headers: body ? { "content-type": "application/json" } : {},
      body: body ? JSON.stringify(body) : undefined,
    });
    if (!r.ok) throw new Error(String(r.status));
    return r.json();
  }

  function when(secs) {
    return secs ? new Date(secs * 1000).toLocaleString() : T.never;
  }

  function render(s) {
    const peer = $("sync-peer");
    peer.replaceChildren();
    if (!s.peer) {
      text(peer, T.no_peer);
    } else {
      const p = document.createElement("p");
      text(p, `${T.peer}: ${s.peer.name} (${s.peer.url})`);
      const l = document.createElement("p");
      text(l, `${T.last_run}: ${when(s.run.last_run)}`);
      const n = document.createElement("p");
      text(n, `${T.next_run}: ` + (s.next_run == null ? T.on_request : `${Math.ceil(s.next_run / 60)} min`));
      peer.append(p, l, n);
    }
    $("sync-now").disabled = !s.peer || s.run.state === "running";
    $("sync-forget").disabled = !s.peer;
    const pr = $("sync-progress");
    pr.replaceChildren();
    const r = s.run;
    if (r.state === "running") {
      const bar = document.createElement("progress");
      bar.max = 100;
      bar.value = r.percent || 0;
      const line = document.createElement("p");
      const eta = r.eta_secs != null ? ` ETA ${Math.ceil(r.eta_secs / 60)} min` : "";
      text(line, `${T.running}: ${r.kind} ${r.percent || 0}%${eta}`);
      pr.append(line, bar);
    } else if (r.state === "failed") {
      const line = document.createElement("p");
      text(line, `${T.failed}: ${r.error || ""}`);
      pr.append(line);
    }
    const rep = r.last_report;
    if (rep) {
      for (const v of [rep.index, rep.maps, rep.wiki]) {
        if (v) { const p = document.createElement("p"); text(p, v); pr.append(p); }
      }
    }
    const box = $("sync-check");
    const ul = box.querySelector("ul");
    ul.replaceChildren();
    for (const c of s.wiki_check || []) {
      const li = document.createElement("li");
      const a = document.createElement("a");
      a.href = "https://wiki.home/" + encodeURIComponent(c.slug);
      a.target = "_blank";
      a.rel = "noopener";
      text(a, c.slug || "/");
      const b = document.createElement("button");
      b.type = "button";
      text(b, T.done);
      b.addEventListener("click", () => call("POST", "/wiki-check/clear", { slug: c.slug }).then(refresh));
      li.append(a, " ", b);
      ul.append(li);
    }
    box.hidden = !(s.wiki_check || []).length;
  }

  async function refresh() {
    try { render(await call("GET", "/state")); } catch (e) { /* the next tick retries */ }
  }

  $("sync-now").addEventListener("click", () =>
    call("POST", "/run", {}).catch(() => alert(T.busy)).then(refresh));
  $("sync-forget").addEventListener("click", () => {
    if (confirm(T.forget_confirm)) call("POST", "/pair/forget", {}).then(refresh);
  });
  let timer = null;
  $("sync-allow").addEventListener("click", async () => {
    const r = await call("POST", "/pair/code");
    const el = $("sync-code");
    let left = r.expires_in;
    el.hidden = false;
    clearInterval(timer);
    const show = () => {
      const m = Math.floor(left / 60), s = String(left % 60).padStart(2, "0");
      text(el, `${r.code} — ${T.code_hint} ${m}:${s}`);
      if (left-- <= 0) { clearInterval(timer); el.hidden = true; }
    };
    show();
    timer = setInterval(show, 1000);
  });
  refresh();
  setInterval(refresh, 3000);
})();
