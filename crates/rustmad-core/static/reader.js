// rustmad — modal reader. A link `a[data-reader]` opens the article in an overlay.
// Without JS the link leads to `/reader?...` as a normal page.
(function () {
  "use strict";

  var modal = document.getElementById("reader-modal");
  if (!modal) return;
  var body = modal.querySelector(".modal-body");
  var closeBtn = modal.querySelector(".modal-close");
  var opener = null;
  var seq = 0;

  function focusables() {
    var sel = 'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"])';
    return Array.prototype.slice.call(modal.querySelectorAll(sel)).filter(function (el) {
      return !el.disabled && el.offsetParent !== null;
    });
  }

  function show(html) {
    // The server builds the fragment: the article text is already escaped.
    body.innerHTML = html;
    body.scrollTop = 0;
  }

  function message(text) {
    body.textContent = "";
    var p = document.createElement("p");
    p.className = "error";
    p.textContent = text;
    body.appendChild(p);
  }

  function open(href, from) {
    var my = ++seq;
    opener = from || document.activeElement;
    message("@@js.t069@@");
    modal.hidden = false;
    document.body.classList.add("modal-open");
    closeBtn.focus();
    fetch(href, { headers: { Accept: "text/html" }, credentials: "same-origin" })
      .then(function (r) {
        return r.text().then(function (t) {
          if (my !== seq) return;
          if (r.ok) show(t);
          else message("@@js.t070@@" + r.status + "): " + t);
        });
      })
      .catch(function () {
        if (my === seq) message("@@js.t071@@");
      });
  }

  function close() {
    seq++;
    modal.hidden = true;
    body.textContent = "";
    document.body.classList.remove("modal-open");
    if (opener && document.contains(opener)) opener.focus();
    opener = null;
  }

  document.addEventListener("click", function (e) {
    if (e.defaultPrevented || e.button !== 0) return;
    if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
    var a = e.target.closest && e.target.closest("a[data-reader]");
    if (!a) return;
    // Only our own reader endpoint: its fragment is safe for innerHTML.
    var href = a.getAttribute("href") || "";
    if (!/^\/reader(\/wiki|\/translation|\/file)?\?/.test(href)) return;
    e.preventDefault();
    open(href, a);
  });

  closeBtn.addEventListener("click", close);
  // A click on the backdrop (outside the window) closes the reader.
  modal.addEventListener("click", function (e) {
    if (e.target === modal) close();
  });

  // Capture phase on window: while the modal is open, keys.js gets no keys.
  window.addEventListener(
    "keydown",
    function (e) {
      if (modal.hidden) return;
      e.stopPropagation();
      if (e.key === "Escape") {
        e.preventDefault();
        close();
      } else if (e.key === "Tab") {
        var list = focusables();
        if (list.length === 0) { e.preventDefault(); return; }
        var first = list[0];
        var last = list[list.length - 1];
        var inside = modal.contains(document.activeElement);
        if (e.shiftKey && (!inside || document.activeElement === first)) {
          e.preventDefault(); last.focus();
        } else if (!e.shiftKey && (!inside || document.activeElement === last)) {
          e.preventDefault(); first.focus();
        }
      }
    },
    true
  );
})();
