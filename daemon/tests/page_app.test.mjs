// Runs page_app.js against a stand-in DOM: when a sheet closes, and when a swiped row stays open.
//   node --test daemon/tests/page_app.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../src/page_app.js", import.meta.url), "utf8");

class Element {
  constructor(classes = [], parent = null) {
    const set = new Set(classes);
    this.classList = {
      add: (c) => set.add(c),
      remove: (c) => set.delete(c),
      contains: (c) => set.has(c),
      toggle: (c, on) => (on ? set.add(c) : set.delete(c)),
    };
    this.style = { removeProperty() {}, setProperty() {} };
    this.parentElement = parent;
    this.open = false;
    this.offsetHeight = 400;
    this.offsetWidth = 80;
  }
  showModal() { this.open = true; }
  close() { this.open = false; }
  focus() {}
  setPointerCapture() {}
  addEventListener() {}
  removeEventListener() {}
}

function page() {
  const listeners = {};
  const timers = new Map();
  let next = 0;
  const window = {};
  const byId = {};
  runInNewContext(source, {
    window,
    Element,
    document: {
      addEventListener: (type, fn) => (listeners[type] ??= []).push(fn),
      getElementById: (id) => byId[id],
    },
    matchMedia: (query) => ({ matches: query.includes("max-width") }),
    setTimeout: (fn) => (timers.set(++next, fn), next),
    clearTimeout: (id) => timers.delete(id),
  });
  return {
    sheetApi: window.wheelSheet,
    byId,
    send: (type, event) => listeners[type]?.forEach((fn) => fn({ type, button: 0, pointerId: 1, pointerType: "touch", ...event })),
    settle: () => { for (const [id, fn] of timers) { timers.delete(id); fn(); } },
  };
}

function sheet(p) {
  const dialog = (p.byId.x = new Element(["w-sheet"]));
  dialog.querySelector = () => null;
  return dialog;
}

test("a sheet reopened while it is closing stays open", () => {
  const p = page();
  const dialog = sheet(p);
  p.sheetApi.open("x");
  p.sheetApi.close("x");
  p.sheetApi.open("x");
  p.settle();
  assert.equal(dialog.open, true);
  p.sheetApi.close("x");
  p.settle();
  assert.equal(dialog.open, false);
});

test("a sheet closes past 40% of its height or on a flick, else springs back", () => {
  for (const [dy, ms, open] of [[120, 1000, true], [220, 1000, false], [80, 40, false]]) {
    const p = page();
    const dialog = sheet(p);
    const head = new Element(["w-sheet-head"]);
    head.closest = (s) => (s.startsWith(".w-grabber") ? { closest: () => dialog } : null);
    p.sheetApi.open("x");
    p.send("pointerdown", { target: head, clientY: 0, clientX: 0, timeStamp: 0 });
    p.send("pointermove", { target: head, clientY: dy, clientX: 0, timeStamp: ms });
    p.send("pointerup", { target: head, clientY: dy, clientX: 0, timeStamp: ms });
    p.settle();
    assert.equal(dialog.open, open, `${dy}px in ${ms}ms`);
  }
});

test("a swiped row stays open past half its action's width", () => {
  for (const [dx, stays] of [[-30, false], [-60, true]]) {
    const p = page();
    const action = new Element(["w-swipe-action"]);
    const row = new Element(["w-swipe"]);
    const cell = new Element(["w-cell"], row);
    row.querySelector = () => action;
    cell.closest = (s) => (s === ".w-swipe" ? row : s === ".w-swipe > .w-cell" ? cell : null);
    p.send("pointerdown", { target: cell, clientX: 200, clientY: 0, timeStamp: 0 });
    p.send("pointermove", { target: cell, clientX: 190, clientY: 0, timeStamp: 500 });
    p.send("pointermove", { target: cell, clientX: 190 + dx, clientY: 0, timeStamp: 1500 });
    p.send("pointerup", { target: cell, clientX: 190 + dx, clientY: 0, timeStamp: 2500 });
    assert.equal(cell.style.transform, stays ? "translateX(-80px)" : "", `${dx}px`);
  }
});
