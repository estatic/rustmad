// Tests of the web import dialog logic (static/web-import.js), with the Russian catalog. Run: node --test.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const wi = require("../web-import.js");

test("checkbox labels", () => {
  assert.equal(wi.checkboxLabel(false), "[ ]");
  assert.equal(wi.checkboxLabel(true), "[■]");
});

test("can import only with a selection and the right to write", () => {
  assert.equal(wi.canImport(0, true), false);
  assert.equal(wi.canImport(2, false), false);
  assert.equal(wi.canImport(1, true), true);
});

test("import summary, plain", () => {
  assert.equal(
    wi.importSummary({ state: "done", merge: false, pages_saved: 2, fragments_saved: 0, fragments_skipped: 0, errors: [] }),
    "Импорт: сохранено 2 стр."
  );
});

test("import summary, merge", () => {
  assert.equal(
    wi.importSummary({ state: "done", merge: true, pages_saved: 1, fragments_saved: 14, fragments_skipped: 31, errors: [] }),
    "Импорт с мержем: сохранено 14 фрагм., пропущено 31 (уже есть). Повторы опираются на существующие источники."
  );
});

test("import summary lists page errors", () => {
  assert.equal(
    wi.importSummary({ state: "done", merge: false, pages_saved: 0, fragments_saved: 0, fragments_skipped: 0,
      errors: [{ n: 1, title: "Voron", error: "Страница уже в библиотеке." }] }),
    "Импорт: сохранено 0 стр.\nVoron: Страница уже в библиотеке."
  );
});

test("modal expired set message", () => {
  assert.equal(
    wi.summaryText(404, { error: "Результаты поиска устарели. Задайте вопрос снова." }),
    "Результаты поиска устарели. Задайте вопрос снова."
  );
  assert.equal(wi.summaryText(404, null), "Результаты поиска устарели. Задайте вопрос снова.");
  assert.equal(wi.summaryText(200, { summary: "О сборке." }), "О сборке.");
  assert.equal(wi.summaryText(502, { error: "сайт ответил ошибкой HTTP 404" }), "Ошибка: сайт ответил ошибкой HTTP 404");
  assert.equal(wi.summaryText(500, null), "Ошибка: ответ 500");
});

test("link label", () => {
  assert.equal(wi.linkLabel(3), "Импортировать из сети (3)");
});

test("poll decision stops on 4xx, retries on 5xx and running", () => {
  assert.equal(wi.pollDecision(200, { state: "done" }), "done");
  assert.equal(wi.pollDecision(200, { state: "running" }), "retry");
  assert.equal(wi.pollDecision(404, { error: "no such import" }), "stop");
  assert.equal(wi.pollDecision(401, null), "stop");
  assert.equal(wi.pollDecision(502, null), "retry");
  assert.equal(wi.pollDecision(0, null), "retry");
});

test("poll stop text", () => {
  assert.equal(wi.pollStopText(404), "Импорт: итог недоступен (ответ 404). Проверьте «Файлы».");
});
