// rustmad — dialog for importing web pages into the library.
// The chat shows the link "Import from the web (N)"; the dialog: links with check boxes on the left,
// the summary of the selected page on the right, at the bottom "Cancel", "Import",
// "Import with merge". Page URLs are not sent from the browser to the server:
// only the set id (`set`) and the link numbers.
(function (root) {
  "use strict";

  var EXPIRED = "@@js.t072@@";
  var TOKEN_KEY = "rustmad-ops-token";

  function checkboxLabel(checked) { return checked ? "[■]" : "[ ]"; }
  function canImport(selected, authed) { return selected > 0 && !!authed; }
  function linkLabel(n) { return "@@js.t073@@" + n + ")"; }

  function importSummary(s) {
    var head = s.merge
      ? "@@js.t074@@ " + s.fragments_saved + " @@js.t075@@ " +
        s.fragments_skipped + " (@@js.t076@@"
      : "@@js.t077@@ " + s.pages_saved + " @@js.t078@@";
    var lines = [head];
    (s.errors || []).forEach(function (e) {
      lines.push((e.title ? e.title + ": " : "") + e.error);
    });
    return lines.join("\n");
  }

  function summaryText(status, body) {
    if (status === 404) return (body && body.error) || EXPIRED;
    if (status === 200 && body && typeof body.summary === "string") return body.summary;
    if (body && typeof body.error === "string") return "@@js.t001@@ " + body.error;
    return "@@js.t079@@ " + status;
  }

  // Polling the result: `done`; 4xx — `stop` (the import is forgotten, for example after a core
  // restart); anything else — `retry`.
  function pollDecision(status, body) {
    if (status === 200 && body && body.state === "done") return "done";
    if (status >= 400 && status < 500) return "stop";
    return "retry";
  }
  function pollStopText(status) {
    return "@@js.t080@@ " + status + "). @@js.t081@@";
  }

  var api = {
    pollDecision: pollDecision,
    pollStopText: pollStopText,
    checkboxLabel: checkboxLabel,
    canImport: canImport,
    linkLabel: linkLabel,
    importSummary: importSummary,
    summaryText: summaryText,
    EXPIRED: EXPIRED
  };

  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
    return;
  }

  // ---------- Browser ----------

  function token() {
    try { return sessionStorage.getItem(TOKEN_KEY) || ""; } catch (e) { return ""; }
  }

  function authed() {
    var chat = document.querySelector("[data-ops-open]");
    return !!(chat && chat.getAttribute("data-ops-open") === "1") || !!token();
  }

  function headers(json) {
    var h = { Accept: "application/json" };
    if (json) h["Content-Type"] = "application/json";
    var t = token();
    if (t) h.Authorization = "Bearer " + t;
    return h;
  }

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  var modal = null;

  function build() {
    modal = el("div", "modal web-import");
    modal.id = "web-import-modal";
    modal.hidden = true;
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-labelledby", "web-import-title");
    var box = el("div", "modal-box");
    var title = el("h2", "wi-title");
    title.id = "web-import-title";
    var cols = el("div", "wi-cols");
    var list = el("ul", "wi-list");
    list.setAttribute("aria-label", "@@js.t082@@");
    var summary = el("div", "wi-summary");
    summary.setAttribute("aria-live", "polite");
    cols.appendChild(list);
    cols.appendChild(summary);
    var hint = el("p", "wi-hint");
    hint.hidden = true;
    hint.appendChild(document.createTextNode("@@js.t083@@ "));
    var a = el("a", "", "/ui/ops");
    a.setAttribute("href", "/ui/ops");
    hint.appendChild(a);
    var actions = el("div", "wi-actions");
    var cancel = el("button", "wi-cancel", "@@js.t084@@");
    var plain = el("button", "wi-import", "@@js.t085@@");
    var merge = el("button", "wi-merge", "@@js.t086@@");
    [cancel, plain, merge].forEach(function (b) { b.type = "button"; actions.appendChild(b); });
    box.appendChild(title);
    box.appendChild(cols);
    box.appendChild(hint);
    box.appendChild(actions);
    modal.appendChild(box);
    document.body.appendChild(modal);
    return modal;
  }

  function open(web, statusLine, opener) {
    if (!modal) build();
    var list = modal.querySelector(".wi-list");
    var summary = modal.querySelector(".wi-summary");
    var hint = modal.querySelector(".wi-hint");
    var cancel = modal.querySelector(".wi-cancel");
    var plain = modal.querySelector(".wi-import");
    var merge = modal.querySelector(".wi-merge");
    var selected = {};
    var blocked = {};
    var cache = {};
    var expired = false;
    var seq = 0;
    var canWrite = authed();

    modal.querySelector(".wi-title").textContent = "@@js.t087@@ " + (web.query || "");
    list.textContent = "";
    summary.textContent = "@@js.t088@@";
    hint.hidden = canWrite;

    function count() { return Object.keys(selected).length; }
    function refresh() {
      var off = expired || !canImport(count(), canWrite);
      plain.disabled = off;
      merge.disabled = off;
    }
    function paint(btn, n) {
      var on = !!selected[n];
      btn.setAttribute("aria-checked", on ? "true" : "false");
      btn.querySelector(".wi-box").textContent = checkboxLabel(on);
      btn.disabled = !!blocked[n];
    }
    function showSummary(status, body) {
      summary.textContent = summaryText(status, body);
    }
    function loadSummary(n, btn) {
      if (cache[n]) { showSummary(cache[n].status, cache[n].body); return; }
      var my = ++seq;
      summary.textContent = "@@js.t089@@";
      fetch("/web/summary?set=" + encodeURIComponent(web.set) + "&n=" + n, {
        credentials: "same-origin", headers: { Accept: "application/json" }
      })
        .then(function (r) {
          return r.json().catch(function () { return null; }).then(function (b) {
            cache[n] = { status: r.status, body: b };
            if (r.status === 404 && (!b || b.error === EXPIRED)) expired = true;
            if (r.status !== 200 || !b || b.importable !== true) {
              blocked[n] = true;
              delete selected[n];
              paint(btn, n);
            }
            refresh();
            if (my === seq) showSummary(r.status, b);
          });
        })
        .catch(function () {
          if (my === seq) summary.textContent = "@@js.t090@@";
        });
    }

    (web.results || []).forEach(function (r) {
      if (!r || typeof r.n !== "number") return;
      var li = el("li");
      var btn = el("button", "wi-row");
      btn.type = "button";
      btn.setAttribute("role", "checkbox");
      btn.appendChild(el("span", "wi-box"));
      btn.appendChild(document.createTextNode(" " + (r.host || "") + " — " + (r.title || r.url || "")));
      btn.title = r.url || "";
      btn.addEventListener("click", function () {
        if (blocked[r.n]) return;
        if (selected[r.n]) delete selected[r.n];
        else selected[r.n] = true;
        paint(btn, r.n);
        refresh();
        loadSummary(r.n, btn);
      });
      paint(btn, r.n);
      li.appendChild(btn);
      list.appendChild(li);
    });
    refresh();

    function close() {
      modal.hidden = true;
      document.body.classList.remove("modal-open");
      document.removeEventListener("keydown", onKey, true);
      cancel.onclick = plain.onclick = merge.onclick = null;
      selected = {};
      seq++;
      if (opener && opener.focus) opener.focus();
    }
    function onKey(e) {
      if (e.key === "Escape") { e.preventDefault(); close(); }
    }
    function start(mergeMode) {
      var items = Object.keys(selected).map(Number).sort(function (a, b) { return a - b; });
      close();
      statusLine.textContent = mergeMode ? "@@js.t091@@" : "@@js.t092@@";
      fetch("/ops/web/import", {
        method: "POST",
        credentials: "same-origin",
        headers: headers(true),
        body: JSON.stringify({ set: web.set, items: items, merge: mergeMode })
      })
        .then(function (r) {
          return r.json().catch(function () { return {}; }).then(function (j) {
            if (r.status !== 202 || !j.id) {
              statusLine.textContent = "@@js.t093@@ " + (j.error || "@@js.t007@@ " + r.status);
              return;
            }
            poll(j.id);
          });
        })
        .catch(function () { statusLine.textContent = "@@js.t094@@"; });
    }
    function poll(id) {
      fetch("/ops/web/import/" + encodeURIComponent(id), {
        credentials: "same-origin", headers: headers(false)
      })
        .then(function (r) {
          return r.json().catch(function () { return null; }).then(function (s) {
            var d = pollDecision(r.status, s);
            if (d === "done") statusLine.textContent = importSummary(s);
            else if (d === "stop") statusLine.textContent = pollStopText(r.status);
            else setTimeout(function () { poll(id); }, 1000);
          });
        })
        .catch(function () { setTimeout(function () { poll(id); }, 1000); });
    }

    cancel.onclick = close;
    plain.onclick = function () { start(false); };
    merge.onclick = function () { start(true); };
    document.addEventListener("keydown", onKey, true);
    modal.hidden = false;
    document.body.classList.add("modal-open");
    var first = list.querySelector(".wi-row");
    (first || cancel).focus();
  }

  // The link under the assistant answer. `web` is the field of the `/chat` response.
  function attach(container, web) {
    if (!web || typeof web.set !== "string" || !Array.isArray(web.results) || !web.results.length) return;
    var box = el("div", "chat-web");
    var link = el("button", "chat-web-link", linkLabel(web.results.length));
    link.type = "button";
    var status = el("div", "chat-web-status");
    status.setAttribute("aria-live", "polite");
    link.addEventListener("click", function () { open(web, status, link); });
    box.appendChild(link);
    box.appendChild(status);
    container.appendChild(box);
  }

  api.attach = attach;
  root.rustmadWebImport = api;
})(this);
