// rustmad — safe display of Markdown in assistant answers.
// Parsing builds a node tree; the DOM is built from text nodes and elements.
// HTML in an answer is plain text. Links only to the reader (`/reader?...`).
(function (root) {
  "use strict";

  var LINK_MD = /^\[([^\]\n]{1,200})\]\((\/reader(?:\/wiki)?\?[^)\s]+)\)/;
  var LINK_BARE = /^\/reader(?:\/wiki)?\?[^\s)\]]+/;

  // TeX simplification: a formula reads as text.
  var TEX = [
    [/\\frac\{([^{}]*)\}\{([^{}]*)\}/g, "($1)/($2)"],
    [/\\sqrt\{([^{}]*)\}/g, "√($1)"],
    [/\\(?:text|mathrm|mathbf|operatorname)\{([^{}]*)\}/g, "$1"],
    [/\\cdot/g, "·"], [/\\times/g, "×"], [/\\approx/g, "≈"], [/\\neq/g, "≠"],
    [/\\leq?(?![a-z])/g, "≤"], [/\\geq?(?![a-z])/g, "≥"], [/\\pm/g, "±"],
    [/\\to/g, "→"], [/\\infty/g, "∞"], [/\\Delta/g, "Δ"], [/\\alpha/g, "α"],
    [/\\beta/g, "β"], [/\\gamma/g, "γ"], [/\\lambda/g, "λ"], [/\\mu/g, "μ"],
    [/\\pi/g, "π"], [/\\rho/g, "ρ"], [/\\sigma/g, "σ"], [/\\omega/g, "ω"],
    [/\\Omega/g, "Ω"], [/\\varepsilon|\\epsilon/g, "ε"], [/\\phi|\\varphi/g, "φ"],
    [/\\[,;:! ]/g, " "]
  ];
  function tex(s) {
    TEX.forEach(function (r) { s = s.replace(r[0], r[1]); });
    return s.replace(/[{}]/g, "").trim();
  }

  function pushText(out, v) {
    if (!v) return;
    var last = out[out.length - 1];
    if (last && last.t === "text") last.v += v;
    else out.push({ t: "text", v: v });
  }

  // Closing marker: not empty inside and no space at the edges.
  function closing(s, i, mark) {
    var j = s.indexOf(mark, i + mark.length);
    if (j < 0) return -1;
    var inner = s.slice(i + mark.length, j);
    if (!inner || /^\s|\s$/.test(inner)) return -1;
    return j;
  }

  function parseInline(s) {
    var out = [];
    var i = 0;
    var buf = "";
    function flush() { pushText(out, buf); buf = ""; }
    while (i < s.length) {
      var rest = s.slice(i);
      var c = s[i];
      var j, m;
      if (c === "`" && (j = s.indexOf("`", i + 1)) > i + 1) {
        flush(); out.push({ t: "code", v: s.slice(i + 1, j) }); i = j + 1; continue;
      }
      if (rest.slice(0, 2) === "$$" && (j = s.indexOf("$$", i + 2)) > i + 2) {
        flush(); out.push({ t: "math", v: tex(s.slice(i + 2, j)) }); i = j + 2; continue;
      }
      if (c === "$" && (j = closing(s, i, "$")) > 0) {
        flush(); out.push({ t: "math", v: tex(s.slice(i + 1, j)) }); i = j + 1; continue;
      }
      if (rest.slice(0, 2) === "**" && (j = closing(s, i, "**")) > 0) {
        flush(); out.push({ t: "b", c: parseInline(s.slice(i + 2, j)) }); i = j + 2; continue;
      }
      if (c === "*" && rest[1] !== "*" && (j = closing(s, i, "*")) > 0) {
        flush(); out.push({ t: "i", c: parseInline(s.slice(i + 1, j)) }); i = j + 1; continue;
      }
      if (c === "[" && (m = LINK_MD.exec(rest))) {
        flush(); out.push({ t: "a", href: m[2], c: parseInline(m[1]) }); i += m[0].length; continue;
      }
      if (c === "/" && (m = LINK_BARE.exec(rest))) {
        flush(); out.push({ t: "a", href: m[0], c: [{ t: "text", v: m[0] }] }); i += m[0].length; continue;
      }
      buf += c;
      i += 1;
    }
    flush();
    return out;
  }

  function parse(text) {
    var lines = String(text).replace(/\r\n?/g, "\n").split("\n");
    var out = [];
    var para = null;
    var list = null;
    function endPara() { para = null; }
    function endList() { list = null; }
    for (var k = 0; k < lines.length; k++) {
      var line = lines[k];
      var m;
      if (/^\s*```/.test(line)) {
        endPara(); endList();
        var code = [];
        for (k += 1; k < lines.length && !/^\s*```/.test(lines[k]); k++) code.push(lines[k]);
        out.push({ t: "pre", v: code.join("\n") });
        continue;
      }
      if (!line.trim()) { endPara(); endList(); continue; }
      if ((m = /^(#{1,6})\s+(.*)$/.exec(line))) {
        endPara(); endList();
        out.push({ t: "h", level: m[1].length, c: parseInline(m[2].trim()) });
        continue;
      }
      var ul = /^\s*[-*+]\s+(.*)$/.exec(line);
      var ol = ul ? null : /^\s*\d+[.)]\s+(.*)$/.exec(line);
      if (ul || ol) {
        endPara();
        var kind = ul ? "ul" : "ol";
        if (!list || list.t !== kind) { list = { t: kind, items: [] }; out.push(list); }
        list.items.push(parseInline((ul || ol)[1]));
        continue;
      }
      endList();
      if (!para) { para = { t: "p", c: [] }; out.push(para); }
      else para.c.push({ t: "br" });
      parseInline(line).forEach(function (n) {
        if (n.t === "text") pushText(para.c, n.v); else para.c.push(n);
      });
    }
    return out;
  }

  // --- DOM (browser only). Not a single insertion as an HTML string.
  function inlineDom(doc, nodes, el) {
    nodes.forEach(function (n) {
      var x;
      if (n.t === "text") { el.appendChild(doc.createTextNode(n.v)); return; }
      if (n.t === "br") { el.appendChild(doc.createElement("br")); return; }
      if (n.t === "code" || n.t === "math") {
        x = doc.createElement("code");
        if (n.t === "math") x.className = "md-math";
        x.textContent = n.v;
      } else if (n.t === "b" || n.t === "i") {
        x = doc.createElement(n.t === "b" ? "strong" : "em");
        inlineDom(doc, n.c, x);
      } else if (n.t === "a") {
        x = doc.createElement("a");
        x.setAttribute("href", n.href);
        x.setAttribute("data-reader", "");
        inlineDom(doc, n.c, x);
      } else return;
      el.appendChild(x);
    });
  }

  function render(text, el) {
    var doc = el.ownerDocument;
    parse(text).forEach(function (b) {
      var x;
      if (b.t === "pre") {
        x = doc.createElement("pre");
        x.textContent = b.v;
      } else if (b.t === "ul" || b.t === "ol") {
        x = doc.createElement(b.t);
        b.items.forEach(function (it) {
          var li = doc.createElement("li");
          inlineDom(doc, it, li);
          x.appendChild(li);
        });
      } else {
        // An answer heading is a bold line, not h1–h6: it does not break the page structure.
        x = doc.createElement("p");
        if (b.t === "h") x.className = "md-h";
        inlineDom(doc, b.c, x);
      }
      el.appendChild(x);
    });
  }

  var api = { parse: parse, parseInline: parseInline, render: render };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.rustmadMd = api;
})(this);
