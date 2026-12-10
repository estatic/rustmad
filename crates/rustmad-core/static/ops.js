// rustmad — operations menu: status, indexing, settings, library.
// Actions go to `/ops/*` with the operations token (Bearer). A human enters the token;
// it lives only in this tab's sessionStorage. Markup is never inserted as a string:
// text nodes only.
(function () {
  "use strict";

  var root = document.getElementById("ops");
  if (!root) return;

  var KEY = "rustmad-ops-token";
  var token = "";
  try { token = sessionStorage.getItem(KEY) || ""; } catch (e) { /* no storage */ }

  function $(id) { return document.getElementById(id); }
  function clear(el) { while (el.firstChild) el.removeChild(el.firstChild); }
  function say(el, text) { if (el) el.textContent = text; }
  function li(text) {
    var x = document.createElement("li");
    x.textContent = text;
    return x;
  }
  function option(value, text) {
    var o = document.createElement("option");
    o.value = value;
    o.textContent = text;
    return o;
  }

  // A request with the operations token. Answer: {ok, status, body}.
  // Open mode (ui.open_ops): no token needed, requests go without it.
  var opsRoot = document.getElementById("ops");
  var OPEN = !!(opsRoot && opsRoot.dataset.opsOpen === "1");
  function authed() { return OPEN || !!token; }
  function ops(method, url, body) {
    var headers = { Accept: "application/json" };
    if (token) headers.Authorization = "Bearer " + token;
    var init = { method: method, credentials: "same-origin", headers: headers };
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(body);
    }
    return fetch(url, init).then(function (r) {
      return r.json().catch(function () { return {}; }).then(function (j) {
        if (r.status === 401) say($("ops-auth-state"), "@@js.t009@@");
        return { ok: r.ok, status: r.status, body: j || {} };
      });
    }, function () {
      return { ok: false, status: 0, body: { error: "@@js.t010@@" } };
    });
  }
  function errText(r) {
    return (r.body && typeof r.body.error === "string") ? r.body.error : "@@js.t007@@ " + r.status;
  }
  // Public data (library, themes): no token.
  function getPublic(url) {
    return fetch(url, { credentials: "same-origin", headers: { Accept: "application/json" } })
      .then(function (r) { return r.ok ? r.json() : {}; }, function () { return {}; });
  }

  // --- Login.
  function setToken(t) {
    token = t;
    try {
      if (t) sessionStorage.setItem(KEY, t); else sessionStorage.removeItem(KEY);
    } catch (e) { /* no storage */ }
    say($("ops-auth-state"), t ? "@@js.t011@@" : "@@js.t012@@");
  }
  $("ops-auth").addEventListener("submit", function (e) {
    e.preventDefault();
    var f = e.target.elements.token;
    setToken(f.value.trim());
    f.value = "";
    refreshStatus();
  refreshTasks();
    refreshPending();
    refreshSettings();
    refreshFiles();
  });
  $("ops-logout").addEventListener("click", function () { setToken(""); });

  // --- Service status.
  function refreshStatus() {
    var list = $("status-list");
    if (!authed()) { clear(list); list.appendChild(li("@@js.t013@@")); return; }
    ops("GET", "/ops/services").then(function (r) {
      clear(list);
      if (!r.ok) { list.appendChild(li("@@js.t001@@ " + errText(r))); return; }
      (r.body.services || []).forEach(function (s) {
        var t = s.name + ": " + s.status + (s.detail ? " (" + s.detail + ")" : "");
        var x = li(t);
        x.className = "svc-" + (s.status === "up" ? "up" : "down");
        list.appendChild(x);
      });
    });
  }
  $("status-refresh").addEventListener("click", refreshStatus);

  // --- Background tasks: core jobs, component jobs, index migration (every 5 s).
  var KINDS = { index: "@@js.t104@@", reindex: "@@js.t105@@", curate: "@@js.t106@@",
    translate: "@@js.t107@@", component: "@@js.t108@@", migrate: "@@js.t109@@", geo: "@@js.t110@@" };
  var STATES = { running: "@@js.t097@@", done: "@@js.t098@@", failed: "@@js.t099@@",
    stalled: "@@js.t100@@" };
  function duration(s) {
    if (s >= 3600) return Math.floor(s / 3600) + " @@js.t101@@ " + Math.floor((s % 3600) / 60) + " @@js.t102@@";
    if (s >= 60) return Math.floor(s / 60) + " @@js.t102@@";
    return s + " @@js.t103@@";
  }
  function refreshTasks() {
    var list = $("tasks-list");
    if (!list || !authed()) return;
    ops("GET", "/ops/jobs").then(function (r) {
      clear(list);
      if (!r.ok) { list.appendChild(li("@@js.t001@@ " + errText(r))); return; }
      var jobs = r.body.jobs || [];
      if (!jobs.length) { list.appendChild(li("@@js.t095@@")); return; }
      jobs.forEach(function (t) {
        var x = document.createElement("li");
        x.className = "task-" + t.state;
        var head = (KINDS[t.kind] || t.kind) + ": " + t.title + " — " + (STATES[t.state] || t.state);
        x.appendChild(document.createTextNode(head + " "));
        var bar = document.createElement("progress");
        bar.max = 100;
        bar.value = t.percent || 0;
        x.appendChild(bar);
        var tail = " " + Math.floor(t.percent || 0) + " %";
        if (t.total) tail += " (" + t.done + "/" + t.total + ")";
        if (t.state === "running" && t.eta_secs != null) tail += ", @@js.t096@@ " + duration(t.eta_secs);
        x.appendChild(document.createTextNode(tail));
        list.appendChild(x);
      });
    });
  }
  if ($("tasks-list")) {
    setInterval(function () { if (!$("status").hidden) refreshTasks(); }, 5000);
  }

  // --- Indexing job: poll until done.
  var JOB_ID = /^[A-Za-z0-9-]{1,64}$/;
  function showJob(j) {
    var p = j.progress || {};
    var lines = [
      "@@js.t014@@ " + j.id + " — " + j.state,
      "@@js.t015@@ " + (p.articles_done || 0) + " / " + (p.articles_total || 0) +
        ", @@js.t016@@ " + (p.chunks_embedded || 0) + ", @@js.t017@@ " + (p.articles_failed || 0)
    ];
    if (typeof j.files_total === "number") {
      lines.push("@@js.t018@@ " + (j.files_done || 0) + " / " + j.files_total);
    }
    if (j.error) lines.push("@@js.t019@@ " + j.error);
    say($("job"), lines.join("\n"));
  }
  function watch(id) {
    if (!JOB_ID.test(id)) return;
    ops("GET", "/ops/jobs/" + id).then(function (r) {
      if (!r.ok) { say($("job"), "@@js.t001@@ " + errText(r)); return; }
      showJob(r.body);
      if (r.body.state === "running" || r.body.state === "queued") {
        setTimeout(function () { watch(id); }, 2000);
      }
    });
  }
  function started(r) {
    if (r.ok && typeof r.body.job_id === "string") watch(r.body.job_id);
    else say($("job"), "@@js.t001@@ " + errText(r));
  }
  var form = $("index-form");
  form.addEventListener("submit", function (e) {
    e.preventDefault();
    var book = form.elements.book.value;
    var coll = form.elements.collection.value.trim();
    if (!book) return;
    if (!confirm("@@js.t020@@" + book + "» @@js.t021@@" + coll + "»?")) return;
    ops("POST", "/ops/index", { book: book, collection: coll }).then(started);
  });
  $("reindex-all").addEventListener("click", function () {
    var coll = form.elements.collection.value.trim();
    if (!confirm("@@js.t022@@" + coll + "»? @@js.t023@@")) return;
    ops("POST", "/ops/reindex", { collection: coll }).then(started);
  });

  // --- Library (public list of Kiwix books).
  getPublic("/library").then(function (j) {
    var list = $("library-list");
    var sel = $("index-book");
    clear(list);
    var books = Array.isArray(j.books) ? j.books : [];
    if (!books.length) list.appendChild(li("@@js.t024@@"));
    books.forEach(function (b) {
      if (!b || typeof b.book !== "string") return;
      var x = document.createElement("li");
      var a = document.createElement("a");
      a.setAttribute("href", "/library/" + encodeURIComponent(b.book) + "/");
      a.textContent = b.title || b.book;
      x.appendChild(a);
      x.appendChild(document.createTextNode(
        " — " + (b.language || "?") + ", @@js.t025@@ " + (b.articles || 0)));
      list.appendChild(x);
      sel.appendChild(option(b.book, b.title || b.book));
    });
  });

  // --- Settings.
  var themeSel = $("theme-select");
  getPublic("/themes").then(function (j) {
    (Array.isArray(j.themes) ? j.themes : []).forEach(function (t) {
      if (typeof t === "string") themeSel.appendChild(option(t, t));
    });
  });
  function saveSetting(key, value) {
    if (!confirm("@@js.t026@@ " + key + " = " + value + " @@js.t027@@")) return false;
    ops("POST", "/ops/settings", { key: key, value: value }).then(function (r) {
      say($("settings-state"), r.ok
        ? "@@js.t028@@ " + key + " = " + value + (key === "ingest.auto_index" ? ". @@js.t029@@" : ". @@js.t030@@")
        : "@@js.t001@@ " + errText(r));
    });
    return true;
  }
  $("theme-form").addEventListener("submit", function (e) {
    e.preventDefault();
    var t = themeSel.value;
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(t)) return;
    // This browser's theme: a cookie, no token. The server checks the name.
    document.cookie = "theme=" + t + "; path=/; max-age=31536000; samesite=lax";
    location.reload();
  });
  $("theme-default").addEventListener("click", function () {
    if (themeSel.value) saveSetting("ui.theme", themeSel.value);
  });
  var modelForm = $("model-form");
  modelForm.addEventListener("submit", function (e) {
    e.preventDefault();
    var m = modelForm.elements.model.value.trim();
    if (m) saveSetting("provider.model", m);
  });

  // Auto-indexing: cancel in the dialog turns the switch back.
  var autoIndex = $("auto-index");
  autoIndex.addEventListener("change", function () {
    if (!saveSetting("ingest.auto_index", autoIndex.checked ? "true" : "false")) {
      autoIndex.checked = !autoIndex.checked;
    }
  });

  // Current setting values from rustmad.toml.
  function refreshSettings() {
    if (!authed()) return;
    ops("GET", "/ops/settings").then(function (r) {
      if (!r.ok) return;
      autoIndex.checked = r.body["ingest.auto_index"] === true;
      var m = r.body["provider.model"];
      if (typeof m === "string") modelForm.elements.model.value = m;
    });
  }
  refreshSettings();

  // --- Operations assistant (ZeroClaw agent `operator`). Confirmation is in the dialog:
  // the agent asks "yes/no" before a change. One session per tab.
  var chatLog = $("ops-chat-log");
  var chatForm = $("ops-chat-form");
  // A random tab session. The server adds the `ops-` prefix.
  var chatSession = Array.prototype.map.call(
    window.crypto.getRandomValues(new Uint8Array(12)),
    function (b) { return ("0" + b.toString(16)).slice(-2); }
  ).join("");

  // --- Agent actions waiting for a human confirmation.
  function refreshPending() {
    var list = $("pending-list");
    if (!authed()) { clear(list); return; }
    ops("GET", "/ops/pending").then(function (r) {
      clear(list);
      if (!r.ok) { list.appendChild(li("@@js.t001@@ " + errText(r))); return; }
      var items = Array.isArray(r.body.pending) ? r.body.pending : [];
      if (!items.length) { list.appendChild(li("@@js.t031@@")); return; }
      items.forEach(function (p) {
        if (!p || typeof p.id !== "string" || !JOB_ID.test(p.id)) return;
        var x = li(String(p.summary) + " ");
        // Full arguments of a component action: the human confirms what they see in full.
        if (typeof p.details === "string") {
          var pre = document.createElement("pre");
          pre.className = "pending-details";
          pre.textContent = p.details;
          x.appendChild(pre);
        }
        var ok = document.createElement("button");
        ok.type = "button";
        ok.textContent = "@@js.t032@@";
        ok.addEventListener("click", function () {
          if (!confirm("@@js.t033@@ " + p.summary + "?")) return;
          ops("POST", "/ops/pending/" + p.id + "/confirm", {}).then(function (r2) {
            if (r2.ok && typeof r2.body.job_id === "string") watch(r2.body.job_id);
            else if (r2.ok && typeof r2.body.component === "string") {
              // The component answered with a tool error: nothing was written.
              if (r2.body.result && r2.body.result.isError) {
                var c = r2.body.result.content;
                var t = Array.isArray(c) && c[0] && typeof c[0].text === "string" ? c[0].text : "";
                say($("job"), "@@js.t034@@ " + t);
              } else {
                say($("job"), "@@js.t035@@ " + p.summary);
              }
            }
            else if (r2.ok) say($("settings-state"), "@@js.t036@@");
            else say($("job"), "@@js.t001@@ " + errText(r2));
            refreshPending();
          });
        });
        var no = document.createElement("button");
        no.type = "button";
        no.textContent = "@@js.t037@@";
        no.addEventListener("click", function () {
          ops("POST", "/ops/pending/" + p.id + "/cancel", {}).then(refreshPending);
        });
        x.appendChild(ok);
        x.appendChild(document.createTextNode(" "));
        x.appendChild(no);
        list.appendChild(x);
      });
    });
  }
  $("pending-refresh").addEventListener("click", refreshPending);
  function chatLine(cls, text) {
    var d = document.createElement("div");
    d.className = "chat-msg " + cls;
    var body = document.createElement(cls === "chat-assistant" && window.rustmadMd ? "div" : "span");
    if (body.tagName === "DIV") { body.className = "chat-text md"; window.rustmadMd.render(text, body); }
    else { body.className = "chat-text"; body.textContent = text; }
    if (cls === "chat-user") {
      var p = document.createElement("span");
      p.className = "chat-prompt";
      p.setAttribute("aria-hidden", "true");
      d.appendChild(p);
    }
    d.appendChild(body);
    chatLog.appendChild(d);
    chatLog.scrollTop = chatLog.scrollHeight;
    return d;
  }
  if (chatForm) {
    chatForm.addEventListener("submit", function (e) {
      e.preventDefault();
      var input = chatForm.elements.message;
      var btn = chatForm.querySelector("button[type=submit]");
      var text = input.value.trim();
      if (!text || btn.disabled) return;
      if (!authed()) { chatLine("chat-error", "@@js.t013@@"); return; }
      chatLine("chat-user", text);
      input.value = "";
      btn.disabled = true;
      var wait = chatLine("chat-wait", "@@js.t006@@");
      ops("POST", "/ops/chat", { message: text, session: chatSession }).then(function (r) {
        wait.remove();
        if (r.ok && typeof r.body.answer === "string") chatLine("chat-assistant", r.body.answer);
        else chatLine("chat-error", "@@js.t001@@ " + errText(r));
        btn.disabled = false;
        input.focus();
        refreshPending();
      });
    });
  }


  // --- Files: streamed upload with progress, list, "Not indexed".
  var STATE_RU = { "new": "@@js.t038@@", indexing: "@@js.t039@@", indexed: "@@js.t040@@", failed: "@@js.t041@@", deleting: "@@js.t042@@" };
  var KIND_RU = { zim: "ZIM", markdown: "Markdown", html: "HTML", pdf: "PDF", audio: "@@js.t043@@", video: "@@js.t044@@" };
  var filesBody = $("files-body");
  var onlyNew = $("files-unindexed");
  function size(n) {
    var u = ["@@js.t045@@", "@@js.t046@@", "@@js.t047@@", "@@js.t048@@"], i = 0;
    while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
    return (i ? n.toFixed(1) : n) + " " + u[i];
  }
  function duration(sec) {
    var h = Math.floor(sec / 3600), m = Math.round((sec % 3600) / 60);
    if (h >= 48) return Math.round(h / 24) + " @@js.t049@@";
    return h ? h + " @@js.t050@@ " + m + " @@js.t051@@" : m + " @@js.t051@@";
  }
  // Text changes only when it is different: no flicker.
  function put(el, text) { if (el.textContent !== text) el.textContent = text; }
  function td(tr) { var c = document.createElement("td"); tr.appendChild(c); return c; }

  // Table rows by file name: created once, then changed in place.
  var rows = {};
  var snapshot = { files: [], jobs: {} };
  function makeRow(name) {
    var r = { tr: document.createElement("tr") };
    put(td(r.tr), name);
    r.kind = td(r.tr);
    r.size = td(r.tr);
    var stc = td(r.tr);
    r.state = document.createElement("div");
    r.prog = document.createElement("div");
    r.bar = document.createElement("progress");
    r.ptext = document.createElement("div");
    r.ptext.className = "progress-text";
    r.prog.appendChild(r.bar);
    r.prog.appendChild(r.ptext);
    stc.appendChild(r.state);
    stc.appendChild(r.prog);
    var act = td(r.tr);
    r.btn = document.createElement("button");
    r.btn.type = "button";
    r.btn.textContent = "@@js.t052@@";
    r.del = document.createElement("button");
    r.del.type = "button";
    r.del.textContent = "@@js.t053@@";
    // ZIM with an offset: "Index" continues, "From the start" is a full pass again
    // (it clears the sources of the old archive version).
    r.fresh = document.createElement("button");
    r.fresh.type = "button";
    r.fresh.textContent = "@@js.t054@@";
    r.msg = document.createElement("div");
    act.appendChild(r.btn);
    act.appendChild(document.createTextNode(" "));
    act.appendChild(r.fresh);
    act.appendChild(document.createTextNode(" "));
    act.appendChild(r.del);
    act.appendChild(r.msg);
    r.fresh.addEventListener("click", function () {
      if (!confirm("@@js.t055@@" + name + "» @@js.t056@@")) return;
      r.fresh.disabled = true;
      put(r.msg, "");
      ops("POST", "/ops/files/" + encodeURIComponent(name) + "/index?from_start=1").then(function (res) {
        r.fresh.disabled = false;
        if (!res.ok) put(r.msg, "@@js.t001@@ " + errText(res));
        else if (!OPEN || !window.EventSource) pollFiles();
      });
    });
    r.del.addEventListener("click", function () {
      if (!confirm("@@js.t057@@" + name + "»? @@js.t058@@")) return;
      r.del.disabled = true;
      put(r.msg, "");
      ops("DELETE", "/ops/files/" + encodeURIComponent(name)).then(function (res) {
        r.del.disabled = false;
        if (!res.ok) put(r.msg, "@@js.t001@@ " + errText(res));
        else if (!OPEN || !window.EventSource) pollFiles();
      });
    });
    r.btn.addEventListener("click", function () {
      r.btn.disabled = true;
      put(r.msg, "");
      ops("POST", "/ops/files/" + encodeURIComponent(name) + "/index").then(function (res) {
        r.btn.disabled = false;
        // The error stays visible until the next click.
        if (!res.ok) put(r.msg, "@@js.t001@@ " + errText(res));
        else if (!OPEN || !window.EventSource) pollFiles();
      });
    });
    return r;
  }
  function render(snap) {
    snapshot = snap;
    var seen = {};
    (snap.files || []).forEach(function (f) {
      seen[f.name] = true;
      var r = rows[f.name];
      if (!r) { r = rows[f.name] = makeRow(f.name); filesBody.appendChild(r.tr); }
      r.tr.hidden = onlyNew.checked && f.state !== "new" && f.state !== "failed";
      put(r.kind, KIND_RU[f.kind] || f.kind);
      put(r.size, size(f.size));
      put(r.state, (STATE_RU[f.state] || f.state) + (f.error ? ": " + f.error : ""));
      var job = f.state === "indexing" && f.job ? (snap.jobs || {})[f.job] : null;
      r.prog.hidden = !job;
      if (job && job.progress) {
        var p = job.progress, total = p.articles_total || 0, done = p.articles_done || 0;
        if (total) { r.bar.max = total; r.bar.value = done; }
        var parts = [];
        if (total) parts.push(done.toLocaleString("ru") + " @@js.t059@@ " + total.toLocaleString("ru") +
          " @@js.t060@@" + (100 * done / total).toFixed(1) + " %)");
        parts.push("@@js.t061@@ " + (p.chunks_embedded || 0).toLocaleString("ru"));
        if (typeof job.eta_secs === "number") parts.push("@@js.t062@@ " + duration(job.eta_secs));
        put(r.ptext, parts.join(", "));
      }
      r.btn.hidden = !(f.state === "new" || f.state === "failed");
      r.fresh.hidden = r.btn.hidden || typeof f.resume !== "number";
      put(r.btn, typeof f.resume === "number" ? "@@js.t063@@" : "@@js.t052@@");
      r.del.hidden = f.state === "indexing" || f.state === "deleting";
    });
    Object.keys(rows).forEach(function (n) {
      if (!seen[n]) { filesBody.removeChild(rows[n].tr); delete rows[n]; }
    });
  }
  onlyNew.addEventListener("change", function () { render(snapshot); });

  // Updates: the server pushes changes itself (Server-Sent Events, "/ops/files/events").
  // Token mode (EventSource sends no headers): poll every 5 s, also without re-rendering.
  var pollTimer = null;
  function pollFiles() {
    clearTimeout(pollTimer);
    if (!authed()) return;
    ops("GET", "/ops/files").then(function (r) {
      if (!r.ok) return;
      var files = r.body.files || [], jobs = {}, wait = [];
      files.forEach(function (f) {
        if (f.state === "indexing" && f.job) {
          wait.push(ops("GET", "/ops/jobs/" + encodeURIComponent(f.job)).then(function (j) {
            if (j.ok) jobs[f.job] = j.body;
          }));
        }
      });
      Promise.all(wait).then(function () { render({ files: files, jobs: jobs }); });
      pollTimer = setTimeout(pollFiles, 5000);
    });
  }
  var events = null;
  function refreshFiles() {
    if (OPEN && window.EventSource) {
      if (events) return;
      events = new EventSource("/ops/files/events");
      events.onmessage = function (e) {
        try { render(JSON.parse(e.data)); } catch (x) { /* broken event — wait for the next one */ }
      };
      return;
    }
    pollFiles();
  }
  function uploadOne(file) {
    return new Promise(function (resolve) {
      var item = li(file.name + ": 0%");
      $("upload-progress").appendChild(item);
      var x = new XMLHttpRequest();
      x.open("POST", "/ops/upload?name=" + encodeURIComponent(file.name));
      if (token) x.setRequestHeader("Authorization", "Bearer " + token);
      x.setRequestHeader("Content-Type", "application/octet-stream");
      x.upload.onprogress = function (e) {
        if (e.lengthComputable) item.textContent = file.name + ": " + Math.floor(e.loaded * 100 / e.total) + "%";
      };
      x.onload = function () {
        var msg = "@@js.t064@@";
        if (x.status !== 201) {
          try { msg = "@@js.t019@@ " + JSON.parse(x.responseText).error; } catch (e) { msg = "@@js.t065@@ " + x.status; }
        }
        item.textContent = file.name + ": " + msg;
        resolve();
      };
      x.onerror = function () { item.textContent = file.name + ": @@js.t066@@"; resolve(); };
      x.send(file);
    });
  }
  $("files-form").addEventListener("submit", function (e) {
    e.preventDefault();
    clear($("upload-progress"));
    if (!authed()) {
      say($("ops-auth-state"), "@@js.t013@@");
      $("upload-progress").appendChild(li("@@js.t067@@"));
      return;
    }
    var list = Array.prototype.slice.call($("files-input").files);
    if (!list.length) { $("upload-progress").appendChild(li("@@js.t068@@")); return; }
    // One file at a time: large ZIM files do not share the channel.
    list.reduce(function (p, f) { return p.then(function () { return uploadOne(f); }); }, Promise.resolve())
      .then(function () { $("files-input").value = ""; if (!events) pollFiles(); });
  });
  say($("ops-auth-state"), token ? "@@js.t011@@" : "@@js.t012@@");
  refreshStatus();
  refreshTasks();
  refreshPending();
  refreshFiles();
  // --- ZIM catalog: "Add books" in the Library tab (spec 2026-12-10-zim-catalog).
  (function () {
    var panel = $("zim-panel");
    if (!panel) return;
    var srcSel = $("zim-source"), mirSel = $("zim-mirror"), list = $("zim-list");
    var note = $("zim-note"), sum = $("zim-summary"), idx = $("zim-index");
    var dl = $("zim-download"), queueEl = $("zim-queue"), form = $("zim-source-form");
    var filter = $("zim-filter"), langSel = $("zim-lang"), catSel = $("zim-category");
    var flavSel = $("zim-flavour");
    var st = { online: false, free: 0, auto: false, entries: [], groups: [], sel: {}, loaded: false };
    var speed = {};
    var GiB = 1073741824;

    var del = document.createElement("button");
    del.type = "button";
    del.id = "zim-del-source";
    del.textContent = "@@js.t135@@";
    del.hidden = true;
    $("zim-add-source").insertAdjacentElement("afterend", del);

    function gb(n) { return (n / GiB).toFixed(n < 10 * GiB ? 1 : 0) + " @@js.t129@@"; }
    function srcName(s) {
      if (s.id === "kiwix") return "@@js.t131@@";
      if (s.id === "collections") return "@@js.t132@@";
      return s.name;
    }
    function custom() { return /^custom-/.test(srcSel.value); }
    function kiwixLike() { return srcSel.value === "kiwix" || srcSel.value === "collections"; }

    function loadSources(select) {
      return ops("GET", "/ops/zim/sources").then(function (r) {
        if (!r.ok) { say(note, "@@js.t001@@ " + errText(r)); return; }
        var b = r.body, keep = select || srcSel.value;
        clear(srcSel);
        (b.sources || []).forEach(function (s) { srcSel.appendChild(option(s.id, srcName(s))); });
        if (keep) srcSel.value = keep;
        if (!srcSel.value && srcSel.options.length) srcSel.selectedIndex = 0;
        if (!mirSel.options.length) {
          (b.mirrors || []).forEach(function (m) {
            mirSel.appendChild(option(m, m.replace(/^https?:\/\//, "").replace(/\/$/, "")));
          });
        }
        st.online = !!b.fetch_online;
        st.free = b.free || 0;
        st.auto = !!b.auto_index;
        if (st.auto) { idx.checked = true; idx.disabled = true; idx.title = "@@js.t128@@"; }
        else { idx.disabled = false; idx.title = ""; }
        del.hidden = !custom();
        mirSel.disabled = !kiwixLike();
        summary();
      });
    }

    function fill(sel, values) {
      var keep = sel.value;
      while (sel.options.length > 1) sel.remove(1);
      values.sort().forEach(function (v) { if (v) sel.appendChild(option(v, v)); });
      sel.value = values.indexOf(keep) >= 0 ? keep : "";
    }

    function loadCatalog(refresh) {
      say(note, "@@js.t126@@");
      clear(list);
      st.sel = {};
      summary();
      var url = "/ops/zim/catalog?source=" + encodeURIComponent(srcSel.value) + (refresh ? "&refresh=1" : "");
      ops("GET", url).then(function (r) {
        if (!r.ok) { say(note, "@@js.t001@@ " + errText(r)); return; }
        st.entries = Array.isArray(r.body.entries) ? r.body.entries : [];
        st.groups = Array.isArray(r.body.groups) ? r.body.groups : [];
        var langs = {}, cats = {}, flavs = {};
        st.entries.forEach(function (e) {
          String(e.language || "").split(",").forEach(function (l) { langs[l.trim()] = 1; });
          cats[e.category || ""] = 1;
          flavs[e.flavour || ""] = 1;
        });
        fill(langSel, Object.keys(langs));
        fill(catSel, Object.keys(cats));
        fill(flavSel, Object.keys(flavs));
        var msg = [];
        if (r.body.error) msg.push(st.entries.length ? "@@js.t001@@ " + r.body.error : "@@js.t122@@");
        if (r.body.fetched_at) msg.push("@@js.t121@@ " + new Date(r.body.fetched_at * 1000).toLocaleString());
        say(note, msg.join(" "));
        render();
      });
    }

    function visible(e) {
      var q = filter.value.trim().toLowerCase();
      if (q && (e.title + " " + e.name + " " + e.file).toLowerCase().indexOf(q) < 0) return false;
      if (langSel.value && String(e.language || "").split(",").map(function (x) { return x.trim(); }).indexOf(langSel.value) < 0) return false;
      if (catSel.value && e.category !== catSel.value) return false;
      if (flavSel.value && e.flavour !== flavSel.value) return false;
      return true;
    }

    function row(e) {
      var x = document.createElement("label");
      x.className = "zim-item";
      var box = document.createElement("input");
      box.type = "checkbox";
      box.dataset.file = e.file;
      var can = e.size != null && e.url && e.mark !== "have";
      box.disabled = !can;
      box.checked = !!st.sel[e.file];
      box.addEventListener("change", function () {
        if (box.checked) st.sel[e.file] = e; else delete st.sel[e.file];
        summary();
      });
      x.appendChild(box);
      var t = document.createElement("span");
      t.className = "zim-title";
      t.textContent = e.title || e.name || e.file;
      x.appendChild(t);
      var meta = [e.language || "", e.flavour || "", e.date || ""].filter(Boolean).join(" · ");
      var m = document.createElement("span");
      m.className = "zim-meta";
      m.textContent = meta;
      x.appendChild(m);
      var s = document.createElement("span");
      s.className = "zim-size";
      if (e.mark === "have") s.textContent = "✓ @@js.t111@@";
      else if (e.size == null) s.textContent = "@@js.t113@@";
      else s.textContent = (e.mark === "newer" ? "↑ @@js.t112@@ · " : "") + gb(e.size);
      x.appendChild(s);
      return x;
    }

    function render() {
      clear(list);
      var byFile = {};
      st.entries.forEach(function (e) { byFile[e.file] = e; });
      var shown = 0;
      if (st.groups.length) {
        st.groups.forEach(function (g) {
          var box = document.createElement("fieldset");
          var legend = document.createElement("legend");
          var all = document.createElement("input");
          all.type = "checkbox";
          legend.appendChild(all);
          legend.appendChild(document.createTextNode(" " + (document.documentElement.lang === "ru" ? g.title_ru : g.title_en) + " — @@js.t118@@"));
          box.appendChild(legend);
          var items = (g.files || []).map(function (f) { return byFile[f]; }).filter(function (e) { return e && visible(e); });
          items.forEach(function (e) { box.appendChild(row(e)); shown++; });
          all.addEventListener("change", function () {
            items.forEach(function (e) {
              if (e.size == null || !e.url || e.mark === "have") return;
              if (all.checked) st.sel[e.file] = e; else delete st.sel[e.file];
            });
            render();
          });
          if (g.missing && g.missing.length) {
            var p = document.createElement("p");
            p.className = "ops-note";
            p.textContent = "@@js.t119@@ " + g.missing.join(", ");
            box.appendChild(p);
          }
          list.appendChild(box);
        });
      } else {
        st.entries.forEach(function (e) { if (visible(e)) { list.appendChild(row(e)); shown++; } });
      }
      summary(shown);
    }

    function summary(shown) {
      var files = Object.keys(st.sel), total = 0;
      files.forEach(function (f) { total += st.sel[f].size || 0; });
      var parts = [];
      if (shown != null) parts.push("@@js.t134@@ " + shown + ".");
      parts.push(files.length ? "@@js.t114@@ " + files.length + " @@js.t115@@ " + gb(total) + "." : "@@js.t133@@");
      parts.push("@@js.t116@@ " + gb(st.free) + ".");
      if (!st.online) parts.push("@@js.t117@@");
      say(sum, parts.join(" "));
      dl.disabled = !st.online || !files.length;
    }

    function fmtTime(sec) {
      if (sec >= 3600) return Math.round(sec / 3600) + " @@js.t101@@";
      if (sec >= 60) return Math.round(sec / 60) + " @@js.t102@@";
      return Math.max(1, Math.round(sec)) + " @@js.t103@@";
    }
    var STATES = { queued: "@@js.t124@@", running: "@@js.t097@@", done: "@@js.t098@@", failed: "@@js.t099@@", cancelled: "@@js.t136@@" };

    function loadQueue() {
      var lib = $("library");
      if (!authed() || (lib && lib.hidden)) return;
      ops("GET", "/ops/zim/queue").then(function (r) {
        if (!r.ok || !Array.isArray(r.body)) return;
        clear(queueEl);
        var now = Date.now() / 1000;
        r.body.forEach(function (q) {
          var p = document.createElement("p");
          var text = (q.title || q.file) + " — " + (STATES[q.state] || q.state);
          if (q.done != null && q.total) {
            text += ", " + Math.floor(100 * q.done / q.total) + " %";
            var last = speed[q.ref];
            if (last && q.done > last.done && now > last.t) {
              var bps = (q.done - last.done) / (now - last.t);
              text += ", " + (bps / 1048576).toFixed(1) + " @@js.t137@@, @@js.t130@@ " + fmtTime((q.total - q.done) / bps);
            }
            speed[q.ref] = { done: q.done, t: now };
          }
          if (q.reason) text += " (" + q.reason + ")";
          p.appendChild(document.createTextNode(text + " "));
          if (q.state === "queued" || q.state === "running") {
            var c = document.createElement("button");
            c.type = "button";
            c.textContent = "@@js.t123@@";
            c.addEventListener("click", function () {
              ops("POST", "/ops/zim/cancel", { ref: q.ref }).then(loadQueue);
            });
            p.appendChild(c);
          }
          queueEl.appendChild(p);
        });
      });
    }

    $("zim-add").addEventListener("click", function () {
      panel.hidden = !panel.hidden;
      $("zim-add").setAttribute("aria-expanded", String(!panel.hidden));
      if (!panel.hidden && !st.loaded) {
        st.loaded = true;
        loadSources().then(function () { loadCatalog(false); });
      }
    });
    $("zim-close").addEventListener("click", function () {
      panel.hidden = true;
      $("zim-add").setAttribute("aria-expanded", "false");
    });
    srcSel.addEventListener("change", function () {
      del.hidden = !custom();
      mirSel.disabled = !kiwixLike();
      loadCatalog(false);
    });
    $("zim-refresh").addEventListener("click", function () { loadCatalog(true); });
    [filter, langSel, catSel, flavSel].forEach(function (el) {
      el.addEventListener(el === filter ? "input" : "change", render);
    });
    $("zim-add-source").addEventListener("click", function () { form.hidden = !form.hidden; });
    form.addEventListener("submit", function (ev) {
      ev.preventDefault();
      var body = { name: form.elements.name.value, kind: form.elements.kind.value, url: form.elements.url.value };
      ops("POST", "/ops/zim/sources", body).then(function (r) {
        if (!r.ok) { say(note, "@@js.t001@@ " + errText(r)); return; }
        form.reset();
        form.hidden = true;
        loadSources(r.body.id).then(function () { loadCatalog(false); });
      });
    });
    del.addEventListener("click", function () {
      if (!custom() || !confirm("@@js.t127@@")) return;
      ops("DELETE", "/ops/zim/sources/" + encodeURIComponent(srcSel.value)).then(function (r) {
        if (!r.ok) { say(note, "@@js.t001@@ " + errText(r)); return; }
        loadSources("kiwix").then(function () { loadCatalog(false); });
      });
    });
    dl.addEventListener("click", function () {
      var files = Object.keys(st.sel);
      if (!files.length) return;
      dl.disabled = true;
      var body = {
        source: srcSel.value,
        mirror: kiwixLike() ? mirSel.value : "",
        index_after: idx.checked,
        files: files
      };
      ops("POST", "/ops/zim/download", body).then(function (r) {
        if (r.status === 409 && r.body.short) say(note, "@@js.t120@@ " + gb(r.body.short) + ".");
        else if (!r.ok) say(note, "@@js.t001@@ " + errText(r));
        else {
          say(note, "@@js.t125@@ " + (r.body.refs || []).length + ".");
          st.sel = {};
          render();
          loadQueue();
        }
        summary();
      });
    });
    loadQueue();
    setInterval(loadQueue, 5000);
  })();

  // Menu navigation: open and focus the section from the address.
  var h = location.hash.slice(1);
  if (h && $(h)) { var head = $("h-" + h); if (head) { head.tabIndex = -1; head.focus(); } }
})();
