// rustmad — chat with the assistant (ZeroClaw through `POST /chat`).
// The model answer is never inserted as HTML: only text nodes and reader links.
// Sessions are kept in the browser's localStorage; the server does not keep them.
(function () {
  "use strict";

  var form = document.getElementById("chat-form");
  var log = document.getElementById("chat-log");
  if (!form || !log) return;
  var input = form.querySelector("[name=message]");
  var button = form.querySelector("button[type=submit]");
  // Right panel. Without it, sources go into the chat feed.
  var srcLog = document.getElementById("sources-log") || log;
  var list = document.getElementById("session-list");
  var newBtn = document.getElementById("session-new");
  // Agent switch (maps 3c): "assistant" or "navigator", kept per session.
  var agentSel = document.getElementById("chat-agent");
  var AGENTS = ["assistant", "navigator"];

  var STORE = "rustmad-chat-sessions";
  var CURRENT = "rustmad-chat-current";
  var MAX_SESSIONS = 20;
  var MAX_ITEMS = 100;
  var ID = /^[A-Za-z0-9._-]{1,128}$/;
  // Threshold of a "weak" source (hybrid search score 0..1).
  var LOW_SCORE = 0.3;

  function newId() {
    var a = new Uint8Array(12);
    (window.crypto || window.msCrypto).getRandomValues(a);
    return Array.prototype.map.call(a, function (b) {
      return ("0" + b.toString(16)).slice(-2);
    }).join("");
  }

  // --- Storage. May be unavailable (private mode): then memory only.
  function load() {
    try {
      var v = JSON.parse(localStorage.getItem(STORE) || "[]");
      if (!Array.isArray(v)) return [];
      return v.filter(function (s) {
        return s && typeof s.id === "string" && ID.test(s.id) && Array.isArray(s.items);
      });
    } catch (e) {
      return [];
    }
  }
  function save() {
    try {
      localStorage.setItem(STORE, JSON.stringify(sessions.slice(0, MAX_SESSIONS)));
    } catch (e) { /* storage unavailable or full */ }
  }
  function remember(id) {
    try { sessionStorage.setItem(CURRENT, id); } catch (e) { /* no storage */ }
  }
  function fresh(agent) {
    return { id: newId(), title: "", at: 0, items: [], agent: agent || "assistant" };
  }

  var sessions = load();
  var current = null;
  try {
    var cid = sessionStorage.getItem(CURRENT);
    sessions.forEach(function (s) { if (s.id === cid) current = s; });
  } catch (e) { /* no storage */ }
  if (!current) current = fresh();
  // Sessions saved before the switch are assistant sessions.
  sessions.forEach(function (s) {
    if (AGENTS.indexOf(s.agent) < 0) s.agent = "assistant";
  });
  if (AGENTS.indexOf(current.agent) < 0) current.agent = "assistant";

  function showAgent() {
    if (agentSel) agentSel.value = current.agent;
  }
  // A new mode starts a new session: the agents do not share a conversation.
  function setAgent(agent) {
    if (AGENTS.indexOf(agent) < 0 || agent === current.agent) return showAgent();
    if (current.items.length) {
      current = fresh(agent);
      remember(current.id);
      render();
      renderList();
    } else {
      current.agent = agent;
    }
    showAgent();
  }
  if (agentSel) {
    agentSel.addEventListener("change", function () {
      setAgent(agentSel.value);
      input.focus();
    });
    document.addEventListener("keydown", function (e) {
      if (e.altKey && !e.ctrlKey && !e.metaKey && (e.key === "n" || e.key === "N" || e.code === "KeyN")) {
        e.preventDefault();
        setAgent(current.agent === "navigator" ? "assistant" : "navigator");
        input.focus();
      }
    });
  }

  // A session with a message comes first in the list. An empty one is not listed.
  function touch(s, firstText) {
    if (!s.title) s.title = firstText.slice(0, 60);
    s.at = Date.now();
    var i = sessions.indexOf(s);
    if (i >= 0) sessions.splice(i, 1);
    sessions.unshift(s);
    if (s.items.length > MAX_ITEMS) s.items.splice(0, s.items.length - MAX_ITEMS);
    save();
    renderList();
  }

  // --- Output.
  // `[text](/reader?...)` or a bare `/reader?...` → a reader link.
  var LINK = /\[([^\]\n]{1,200})\]\((\/reader(?:\/wiki|\/translation|\/file)?\?[^)\s]+)\)|(\/reader(?:\/wiki|\/translation|\/file)?\?[^\s)\]]+)/g;

  function appendText(el, text) {
    var last = 0;
    var m;
    LINK.lastIndex = 0;
    while ((m = LINK.exec(text)) !== null) {
      if (m.index > last) el.appendChild(document.createTextNode(text.slice(last, m.index)));
      var a = document.createElement("a");
      a.setAttribute("href", m[2] || m[3]);
      a.setAttribute("data-reader", "");
      a.textContent = m[1] || m[3];
      el.appendChild(a);
      last = LINK.lastIndex;
    }
    if (last < text.length) el.appendChild(document.createTextNode(text.slice(last)));
  }

  // Like `tail`: new lines at the bottom, scrolling follows the end.
  function tail(el) {
    el.scrollTop = el.scrollHeight;
  }

  function clear(el) {
    while (el.firstChild) el.removeChild(el.firstChild);
  }

  function add(role, text, extra) {
    var item = document.createElement("div");
    item.className = "chat-msg chat-" + role;
    // Like a terminal: the question after the prompt, the answer without a prefix.
    var who = document.createElement("span");
    if (role === "user") {
      who.className = "chat-prompt";
      who.setAttribute("aria-hidden", "true");
    } else {
      who.className = "chat-who";
      who.textContent = role === "error" ? "@@js.t001@@ " : "";
    }
    item.appendChild(who);
    var md = role === "assistant" && window.rustmadMd;
    var body = document.createElement(md ? "div" : "span");
    body.className = md ? "chat-text md" : "chat-text";
    // Markdown through md.js (a node tree, no HTML strings). Without it — text and links.
    if (md) window.rustmadMd.render(text, body);
    else if (role === "assistant") appendText(body, text);
    else body.textContent = text;
    item.appendChild(body);
    if (extra) {
      var meta = document.createElement("span");
      meta.className = "chat-model";
      meta.textContent = " [" + extra + "]";
      item.appendChild(meta);
    }
    if (role === "wait") {
      var cur = document.createElement("span");
      cur.className = "term-cursor";
      cur.setAttribute("aria-hidden", "true");
      item.appendChild(cur);
    }
    log.appendChild(item);
    tail(log);
    return item;
  }

  // Answer sources: a rustmad search for the question. Links open the reader (reader.js).
  function addSources(sources, question) {
    if (!Array.isArray(sources) || !sources.length) return;
    var box = document.createElement("div");
    box.className = "chat-sources";
    var head = document.createElement("div");
    var p = document.createElement("span");
    p.className = "chat-prompt";
    p.setAttribute("aria-hidden", "true");
    head.appendChild(p);
    head.appendChild(document.createTextNode(question ? question : "@@js.t002@@"));
    box.appendChild(head);
    var ol = document.createElement("ol");
    // Weak sources (score below the threshold) go into a folded block under the main ones.
    var weak = document.createElement("ol");
    sources.forEach(function (s) {
      if (!s || typeof s.title !== "string") return;
      var target = typeof s.score === "number" && s.score < LOW_SCORE ? weak : ol;
      var li = document.createElement("li");
      if (typeof s.reader === "string" && /^\/reader(\/translation|\/file)?\?/.test(s.reader)) {
        var a = document.createElement("a");
        a.setAttribute("href", s.reader);
        a.setAttribute("data-reader", "");
        a.textContent = s.title;
        li.appendChild(a);
      } else {
        li.appendChild(document.createTextNode(s.title));
      }
      if (typeof s.score === "number") {
        var sc = document.createElement("span");
        sc.className = "chat-model";
        sc.textContent = " " + s.score.toFixed(2);
        li.appendChild(sc);
      }
      target.appendChild(li);
    });
    if (ol.firstChild) box.appendChild(ol);
    if (weak.firstChild) {
      var details = document.createElement("details");
      details.className = "chat-sources-weak";
      var sum = document.createElement("summary");
      sum.textContent = "@@js.t003@@" + weak.childNodes.length +
        ", @@js.t004@@ " + LOW_SCORE.toFixed(2) + ")";
      details.appendChild(sum);
      details.appendChild(weak);
      box.appendChild(details);
    }
    srcLog.appendChild(box);
    tail(srcLog);
  }

  function show(it) {
    if (!it || typeof it.text !== "string") return;
    if (it.role === "user") add("user", it.text);
    else if (it.role === "assistant") {
      add("assistant", it.text, typeof it.model === "string" ? it.model : "");
      addSources(it.sources, it.q);
      // Web links: "Import from the web (N)" under the answer.
      if (it.web && window.rustmadWebImport) {
        window.rustmadWebImport.attach(log, it.web);
        tail(log);
      }
    } else if (it.role === "error") add("error", it.text);
  }

  function render() {
    clear(log);
    if (srcLog !== log) clear(srcLog);
    current.items.forEach(show);
  }

  function renderList() {
    if (!list) return;
    clear(list);
    sessions.slice(0, MAX_SESSIONS).forEach(function (s) {
      var li = document.createElement("li");
      var b = document.createElement("button");
      b.setAttribute("type", "button");
      if (s === current) b.setAttribute("aria-current", "true");
      var when = s.at ? new Date(s.at).toLocaleString() + " · " : "";
      b.textContent = when + (s.title || "@@js.t005@@");
      b.addEventListener("click", function () {
        current = s;
        remember(s.id);
        render();
        renderList();
        showAgent();
        input.focus();
      });
      li.appendChild(b);
      list.appendChild(li);
    });
  }

  if (newBtn) {
    newBtn.addEventListener("click", function () {
      if (current.items.length) {
        current = fresh(current.agent);
        remember(current.id);
        render();
        renderList();
      }
      input.focus();
    });
  }

  function record(s, it) {
    s.items.push(it);
    touch(s, s.items[0].text);
    if (s === current) show(it);
  }

  form.addEventListener("submit", function (e) {
    e.preventDefault();
    var text = input.value.trim();
    if (!text || button.disabled) return;
    // The answer goes to the session of the question, even if the user switched sessions.
    var s = current;
    remember(s.id);
    record(s, { role: "user", text: text });
    input.value = "";
    button.disabled = true;
    var wait = add("wait", "@@js.t006@@");
    fetch("/chat", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify({ message: text, session: s.id, agent: s.agent })
    })
      .then(function (r) {
        return r.json().catch(function () { return {}; }).then(function (j) {
          wait.remove();
          if (r.ok && typeof j.answer === "string") {
            record(s, {
              role: "assistant",
              text: j.answer,
              model: typeof j.model === "string" ? j.model : "",
              sources: Array.isArray(j.sources) ? j.sources : [],
              web: j.web && typeof j.web === "object" ? j.web : null,
              q: text
            });
          } else {
            record(s, { role: "error", text: (j && j.error) || "@@js.t007@@ " + r.status });
          }
        });
      })
      .catch(function () {
        wait.remove();
        record(s, { role: "error", text: "@@js.t008@@" });
      })
      .then(function () {
        button.disabled = false;
        input.focus();
      });
  });

  render();
  renderList();
  showAgent();
})();
