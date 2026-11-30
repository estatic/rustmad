// rustmad — keyboard control of the UI.
// Basic navigation (links, accesskey, Tab) works without this script too.
(function () {
  "use strict";

  function visibleFocusables() {
    var sel = 'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"])';
    return Array.prototype.slice.call(document.querySelectorAll(sel)).filter(function (el) {
      return el.offsetParent !== null && !el.disabled;
    });
  }

  function focusRelative(dir) {
    var list = visibleFocusables();
    if (list.length === 0) return;
    var i = list.indexOf(document.activeElement);
    var next = i < 0 ? (dir > 0 ? 0 : list.length - 1) : (i + dir + list.length) % list.length;
    list[next].focus();
  }

  document.addEventListener("keydown", function (e) {
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    var tag = (document.activeElement && document.activeElement.tagName) || "";
    var typing = /^(INPUT|TEXTAREA|SELECT)$/.test(tag);
    var search = document.querySelector('input[type="search"]');

    switch (e.key) {
      case "/":
        if (!typing && search) {
          e.preventDefault();
          // Search is folded into <details>: open it before focusing.
          var det = search.closest && search.closest("details");
          if (det) det.open = true;
          search.focus(); search.select();
        }
        break;
      case "F1": {
        e.preventDefault();
        var hints = document.getElementById("hints");
        if (hints) { hints.scrollIntoView(); hints.focus(); }
        break;
      }
      case "F3":
        e.preventDefault(); history.back();
        break;
      case "ArrowDown":
        // Work from an input field too: arrows move focus to the results/links.
        e.preventDefault(); focusRelative(1);
        break;
      case "ArrowUp":
        e.preventDefault(); focusRelative(-1);
        break;
      case "Escape":
        if (typing && document.activeElement) { document.activeElement.blur(); }
        else { history.back(); }
        break;
    }
  });
})();
