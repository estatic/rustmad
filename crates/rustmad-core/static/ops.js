// rustmad — меню управления (C.2): статус, индексация, настройки, библиотека.
// Действия идут в `/ops/*` с токеном операций (Bearer). Токен вводит человек;
// он живёт только в sessionStorage этой вкладки. Разметка не вставляется строкой:
// только текстовые узлы.
(function () {
  "use strict";

  var root = document.getElementById("ops");
  if (!root) return;

  var KEY = "rustmad-ops-token";
  var token = "";
  try { token = sessionStorage.getItem(KEY) || ""; } catch (e) { /* нет хранилища */ }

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

  // Запрос с токеном операций. Ответ — {ok, status, body}.
  // Открытый режим (ui.open_ops): токен не нужен, запросы идут без него.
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
  // Публичные данные (библиотека, темы): без токена.
  function getPublic(url) {
    return fetch(url, { credentials: "same-origin", headers: { Accept: "application/json" } })
      .then(function (r) { return r.ok ? r.json() : {}; }, function () { return {}; });
  }

  // --- Вход.
  function setToken(t) {
    token = t;
    try {
      if (t) sessionStorage.setItem(KEY, t); else sessionStorage.removeItem(KEY);
    } catch (e) { /* нет хранилища */ }
    say($("ops-auth-state"), t ? "@@js.t011@@" : "@@js.t012@@");
  }
  $("ops-auth").addEventListener("submit", function (e) {
    e.preventDefault();
    var f = e.target.elements.token;
    setToken(f.value.trim());
    f.value = "";
    refreshStatus();
    refreshPending();
    refreshSettings();
    refreshFiles();
  });
  $("ops-logout").addEventListener("click", function () { setToken(""); });

  // --- Статус служб.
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

  // --- Задача индексации: опрос до конца.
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

  // --- Библиотека (публичный список книг Kiwix).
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

  // --- Настройки.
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
    // Тема этого браузера: cookie, без токена. Сервер проверит имя.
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

  // Автоиндексирование (v3): отмена в диалоге возвращает переключатель назад.
  var autoIndex = $("auto-index");
  autoIndex.addEventListener("change", function () {
    if (!saveSetting("ingest.auto_index", autoIndex.checked ? "true" : "false")) {
      autoIndex.checked = !autoIndex.checked;
    }
  });

  // Текущие значения настроек из rustmad.toml.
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

  // --- Ассистент управления (агент ZeroClaw `operator`). Подтверждение — в диалоге:
  // агент спрашивает «да/нет» перед изменением. Одна сессия на вкладку.
  var chatLog = $("ops-chat-log");
  var chatForm = $("ops-chat-form");
  // Случайная сессия вкладки. Префикс `ops-` ставит сервер.
  var chatSession = Array.prototype.map.call(
    window.crypto.getRandomValues(new Uint8Array(12)),
    function (b) { return ("0" + b.toString(16)).slice(-2); }
  ).join("");

  // --- Действия агента, ждущие подтверждения человека.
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
        // Полные аргументы действия компонента: человек подтверждает то, что видит целиком.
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
              // Компонент ответил ошибкой инструмента: запись не сделана.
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


  // --- Файлы (v3 G.3): загрузка потоком с прогрессом, список, «Не проиндексировано».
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
  // Текст меняется, только если стал другим: без мигания.
  function put(el, text) { if (el.textContent !== text) el.textContent = text; }
  function td(tr) { var c = document.createElement("td"); tr.appendChild(c); return c; }

  // Строки таблицы по имени файла: создаются один раз, дальше меняются на месте.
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
    // ZIM с офсетом: «Индексировать» продолжает, «С начала» — полный проход заново
    // (чистит источники старой версии архива).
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
        // Ошибка остаётся видна до следующего нажатия.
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

  // Обновления: сервер сам присылает изменения (Server-Sent Events, "/ops/files/events").
  // Режим с токеном (EventSource не шлёт заголовки) — опрос раз в 5 с, тоже без перерисовки.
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
        try { render(JSON.parse(e.data)); } catch (x) { /* битое событие — ждать следующее */ }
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
    // По одному файлу: большие ZIM не делят канал.
    list.reduce(function (p, f) { return p.then(function () { return uploadOne(f); }); }, Promise.resolve())
      .then(function () { $("files-input").value = ""; if (!events) pollFiles(); });
  });
  say($("ops-auth-state"), token ? "@@js.t011@@" : "@@js.t012@@");
  refreshStatus();
  refreshPending();
  refreshFiles();
  // Переход по меню: раскрыть и сфокусировать раздел из адреса.
  var h = location.hash.slice(1);
  if (h && $(h)) { var head = $("h-" + h); if (head) { head.tabIndex = -1; head.focus(); } }
})();
