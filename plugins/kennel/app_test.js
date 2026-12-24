// node --test app_test.js   (from plugins/kennel)
// Runs web/app.js whole against a stand-in DOM that holds only what the page uses.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

class Node {
  constructor(tag) {
    Object.assign(this, { tag, children: [], listeners: {}, attributes: {}, dataset: {}, style: { setProperty() {}, }, className: "", id: "", type: "",
      title: "", ariaLabel: "", value: "", checked: false, hidden: false, scrollTop: 0, offsetWidth: 0, offsetHeight: 0 });
    this.classList = { add() {}, remove() {} };
  }
  get options() { return this.children; }
  get textContent() { return this.children.map((c) => (typeof c === "string" ? c : c.textContent)).join(""); }
  set textContent(text) { this.children = [String(text)]; }
  append(...kids) { this.children.push(...kids); }
  replaceChildren(...kids) { this.children = kids; }
  setAttribute(name, value) { this.attributes[name] = value; }
  addEventListener(type, f) { (this.listeners[type] ||= []).push(f); }
  click() { for (const f of this.listeners.click || []) f({ target: this, stopPropagation() {}, preventDefault() {} }); }
  contains(n) { return n === this || this.children.some((c) => typeof c !== "string" && c.contains(n)); }
  all(match) {
    return this.children.filter((c) => typeof c !== "string").flatMap((c) => [...(match(c) ? [c] : []), ...c.all(match)]);
  }
  focus() {}
  close() {}
  getBoundingClientRect() { return { left: 0, right: 0, top: 0, bottom: 0 }; }
}

const has = (name) => (n) => n.className.split(" ").includes(name);

// The page, loaded and on its first view: `page.send` feeds the open stream, `page.posts` holds each action sent.
function load() {
  const ids = {};
  for (const id of ["views", "controls", "notes", "content", "out", "menu", "sheet", "sheet-title", "sheet-body"]) ids[id] = new Node("div");
  const sources = [], posts = [], store = {};
  const context = {
    document: {
      createElement: (tag) => new Node(tag),
      getElementById: (id) => ids[id] || ids.controls.all((n) => n.id === id)[0] || null,
      addEventListener() {},
      activeElement: null,
    },
    location: { pathname: "/web/index.html" },
    localStorage: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = v; } },
    matchMedia: () => ({ matches: false }),
    innerWidth: 800,
    innerHeight: 600,
    addEventListener() {},
    wheelSheet: { open() {}, close() {} },
    URLSearchParams,
    EventSource: class {
      constructor(url) { this.url = url; sources.push(this); }
      close() {}
    },
    fetch: async (url, init) => {
      posts.push(JSON.parse(init.body));
      return { ok: true, json: async () => ({ code: 0, stdout: "", stderr: "" }) };
    },
  };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, "web", "app.js"), "utf8"), context);
  const content = ids.content;
  return {
    ids,
    posts,
    send: (message) => sources.at(-1).onmessage({ data: JSON.stringify(message) }),
    view: (name) => ids.views.children.find((b) => b.dataset.view === name).click(),
    // Each drawn row's cells as text, and each section's heading.
    rows: () => content.all(has("row")).map((r) => r.children.filter((c) => c.className.startsWith("td")).map((c) => c.textContent)),
    sections: () => content.all(has("section")).map((n) => n.textContent),
    // Open the menu of the row at `i` and pick the item labelled `label`.
    pick: (i, label) => {
      content.all(has("row"))[i].all(has("more"))[0].click();
      ids.menu.children.find((b) => b.textContent === label).click();
    },
  };
}

test("kennel's route and profile lines become rows, a folder's tools on one", () => {
  const page = load();
  page.send({ dir: "/p" });
  page.send({ slot: "routes", error: null, value: [
    "Routes (~/.config/kennel/routes):",
    "  /a dir                                        → work (claude) [until 2026-12-25 02:35]",
    "  /a dir                                        → work (codex) [until 2026-12-25 02:35]",
    "  /b → personal (claude)",
    "  /c → gone (claude) [IGNORED — no such profile]",
    "Profiles:",
    "  personal   claude ~/.claude",
    "  work       claude ~/.claude-work",
  ] });
  assert.deepStrictEqual(page.rows(), [
    ["/a dir", "work", "claude, codex", "until 2026-12-25 02:35"],
    ["/b", "personal", "claude", ""],
    ["/c", "gone", "claude", "IGNORED — no such profile"],
    ["personal", "", "", "claude ~/.claude"],
    ["work", "", "", "claude ~/.claude-work"],
  ]);
});

test("kennel doctor's lines become checks under their headings", () => {
  const page = load();
  page.view("doctor");
  page.send({ slot: "doctor", error: null, value: ["Config", "ok    config.toml parses", "FAIL  hooks are stale", "  (no [hooks] opt-in)", "", "kennel: 1 problem(s)"] });
  assert.deepStrictEqual(page.rows(), [["config.toml parses", "ok"], ["hooks are stale", "FAIL"], ["(no [hooks] opt-in)", ""]]);
  assert.deepStrictEqual(page.sections(), ["Config  3", "kennel: 1 problem(s)  0"]);
});

test("Move into the vault asks first and nothing moves before the answer; Unlink does not ask", async () => {
  const page = load();
  page.view("skills");
  page.send({ dir: "/p" });
  page.send({ slot: "harness", error: null, value: { blocks: [{ scope: "project", path: "/p/.claude/skills", entries: [
    { name: "own", path: "/p/.claude/skills/own", files: ["SKILL.md"] },
    { name: "linked", path: "/p/.claude/skills/linked", files: ["SKILL.md"], vault: true },
  ] }] } });
  const sheet = () => page.ids["sheet-body"].children;

  page.pick(0, "Move into the vault");
  assert.match(sheet()[0].textContent, /moves the original folder to the Trash/);
  assert.strictEqual(page.posts.length, 0);
  sheet().find((n) => n.textContent === "Cancel").click();
  assert.strictEqual(page.posts.length, 0);

  page.pick(0, "Move into the vault");
  sheet().find((n) => n.className === "destructive").click();
  assert.deepStrictEqual(page.posts, [{ action: "vault_add", args: { path: "/p/.claude/skills/own", scope: "/p", harness: "claude" } }]);
  await new Promise(setImmediate);

  page.pick(1, "Unlink: keep a recorded copy here");
  assert.strictEqual(page.posts.at(-1).action, "vault_unlink");
  await new Promise(setImmediate);
});
