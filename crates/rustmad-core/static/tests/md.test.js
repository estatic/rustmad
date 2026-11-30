// Tests of the Markdown parsing of assistant answers (static/md.js). Run: node --test.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const md = require("../md.js");

test("plain text is one paragraph", () => {
  assert.deepEqual(md.parse("Привет"), [{ t: "p", c: [{ t: "text", v: "Привет" }] }]);
});

test("blank line splits paragraphs, single newline is a break", () => {
  assert.deepEqual(md.parse("a\nb\n\nc"), [
    { t: "p", c: [{ t: "text", v: "a" }, { t: "br" }, { t: "text", v: "b" }] },
    { t: "p", c: [{ t: "text", v: "c" }] },
  ]);
});

test("bold, italic, code", () => {
  assert.deepEqual(md.parseInline("**Ток** и *сила* `I`"), [
    { t: "b", c: [{ t: "text", v: "Ток" }] },
    { t: "text", v: " и " },
    { t: "i", c: [{ t: "text", v: "сила" }] },
    { t: "text", v: " " },
    { t: "code", v: "I" },
  ]);
});

test("inline math keeps formula, drops dollars and simple TeX commands", () => {
  assert.deepEqual(md.parseInline("$U = I \\cdot R$"), [{ t: "math", v: "U = I · R" }]);
});

test("headings", () => {
  assert.deepEqual(md.parse("## Итог"), [{ t: "h", level: 2, c: [{ t: "text", v: "Итог" }] }]);
});

test("bullet and numbered lists", () => {
  assert.deepEqual(md.parse("- a\n- **b**"), [
    { t: "ul", items: [[{ t: "text", v: "a" }], [{ t: "b", c: [{ t: "text", v: "b" }] }]] },
  ]);
  assert.deepEqual(md.parse("1. x\n2. y"), [
    { t: "ol", items: [[{ t: "text", v: "x" }], [{ t: "text", v: "y" }]] },
  ]);
});

test("fenced code block is kept verbatim", () => {
  assert.deepEqual(md.parse("```\n**not bold**\n```"), [{ t: "pre", v: "**not bold**" }]);
});

test("only reader links become links; others stay text", () => {
  assert.deepEqual(md.parseInline("[Ток](/reader?book=b&path=p)"), [
    { t: "a", href: "/reader?book=b&path=p", c: [{ t: "text", v: "Ток" }] },
  ]);
  assert.deepEqual(md.parseInline("[x](javascript:alert(1))"), [
    { t: "text", v: "[x](javascript:alert(1))" },
  ]);
  assert.deepEqual(md.parseInline("см. /reader?book=b&path=p"), [
    { t: "text", v: "см. " },
    { t: "a", href: "/reader?book=b&path=p", c: [{ t: "text", v: "/reader?book=b&path=p" }] },
  ]);
});

test("html is plain text", () => {
  assert.deepEqual(md.parseInline("<b>x</b>"), [{ t: "text", v: "<b>x</b>" }]);
});

test("unclosed markers stay as text", () => {
  assert.deepEqual(md.parseInline("2 * 3 = 6"), [{ t: "text", v: "2 * 3 = 6" }]);
  assert.deepEqual(md.parseInline("**open"), [{ t: "text", v: "**open" }]);
});
