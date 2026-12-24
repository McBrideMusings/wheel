// The kennel pane's page: the routes kennel keeps, what a harness gets in this project or globally, the vault and
// kennel doctor's checks, with a row's menu running the vault's writes and opening a listed file's history.
// One EventSource carries the feeds the view reads (backend.py, /events); /action runs a kennel.* action.
(() => {
  const VIEWS = [["routes", "Routes"], ["skills", "Skills"], ["guidance", "Guidance"], ["permissions", "Permissions"],
    ["hooks", "Hooks"], ["mcp", "MCP"], ["vault", "Vault"], ["doctor", "Doctor"]];
  const HARNESSES = [["claude", "Claude"], ["codex", "Codex"], ["pi", "pi"]];
  const SCOPES = [["project", "This project"], ["global", "Global"]];
  const DETAIL = { skills: "Files", guidance: "", permissions: "Decision", hooks: "Command", mcp: "Server" };
  const NAME = { skills: "Skill", guidance: "File", permissions: "Rule", hooks: "Event", mcp: "Name" };

  const saved = `kennel ${location.pathname}`;
  const s = { view: "routes", harness: "claude", scope: "project", path: "", profile: "", permanent: false,
    ...JSON.parse(localStorage.getItem(saved) || "{}") };
  // file is the file whose history shows ({path, section, scope, harness}), rev the commit whose text shows ("" for
  // the file now, null for the list of commits).
  let file = null, rev = null, dir = "", data = {}, out = "", lost = false, source = null;
  const sorts = {}, widths = {}, orders = {};

  const $ = (id) => document.getElementById(id);
  const el = (tag, props = {}, ...kids) => {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(props)) {
      if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
      else if (k in n && k !== "list") n[k] = v;
      else n.setAttribute(k, v);
    }
    n.append(...kids.filter((k) => k !== null && k !== undefined));
    return n;
  };
  const ICONS = {
    more: "M3.5 8h.01M8 8h.01M12.5 8h.01",
    back: "M10 3L5 8l5 5",
    add: "M8 3v10M3 8h10",
    now: "M4 2h5l3 3v9H4zM9 2v3h3M6 8h4M6 11h4",
    list: "M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01",
  };
  const icon = (name, label, onclick, cls = "") => {
    const b = el("button", { type: "button", className: `icon ${cls}`, title: label, ariaLabel: label, onclick });
    b.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="${ICONS[name]}"/></svg>`;
    return b;
  };
  const select = (label, options, value, onchange) => {
    const n = el("select", { ariaLabel: label, title: label, onchange: () => onchange(n.value) },
      ...options.map(([v, t]) => el("option", { value: v }, t)));
    n.value = value;
    return n;
  };
  const leaf = (path) => (path || "").match(/[^/]*$/)[0];
  const lines = (slot) => (data[slot]?.value) || [];

  // ───────────────────────────── kennel's text and JSON ─────────────────────────────

  // `kennel route --all`, then `kennel profile`: the routes, one line per path and tool, and the profiles (name,
  // homes). The lines of one path with the same profile and end are one route listing its tools.
  const parseRoutes = (ls) => {
    const routes = [], profiles = [];
    let part = null;
    for (const l of ls) {
      if (l.startsWith("Routes")) part = "routes";
      else if (l.startsWith("Profiles")) part = "profiles";
      else if (part === "routes") {
        const m = l.match(/^\s+(.*?)\s+→\s+(\S+)(?:\s+\((\S+)\))?(.*)$/);
        if (!m) continue;
        const [, path, profile, tool] = m, status = m[4].trim().replace(/^\[|\]$/g, "").replace(/\]\s*\[/g, ", ");
        const same = routes.find((r) => r.path === path && r.profile === profile && r.status === status);
        if (same) same.tools.push(tool);
        else routes.push({ path, profile, status, tools: tool ? [tool] : [] });
      } else if (part === "profiles") {
        const m = l.match(/^\s+(\S+)\s+(.*)$/);
        if (m) profiles.push({ name: m[1], homes: m[2] });
      }
    }
    return { routes, profiles };
  };
  const cell = (text, extra = {}) => ({ text: text ?? "", ...extra });
  const muted = (text) => cell(text, { mono: true, tone: "muted" });

  const entryCells = (section, e) => {
    if (section === "skills") return { name: cell(e.name), detail: cell(`${e.vault ? "vault · " : ""}${(e.files || []).length} files`), where: muted(e.path) };
    if (section === "guidance") return { name: cell(e.rel || leaf(e.path)), detail: cell(""), where: muted(e.path) };
    if (section === "permissions") return { name: cell(e.rule, { mono: true }), detail: cell(e.decision, { tone: e.decision === "deny" ? "bad" : e.decision === "allow" ? "ok" : "muted" }), where: muted(e.file) };
    if (section === "hooks") return { name: cell((e.event || "") + (e.matcher ? ` · ${e.matcher}` : "")), detail: cell(e.command || e.script, { mono: true }), where: muted(e.file) };
    const cmd = [e.command || e.url || "", ...(e.args || [])].join(" ");
    return { name: cell(e.name), detail: cell(`${e.type || ""}  ${cmd}`, { mono: true }), where: muted(e.file) };
  };
  // The absolute paths of the files one harness entry lists, as the gate reads them.
  const entryFiles = (e) => [...(e.files ? e.files.map((f) => `${e.path}/${f}`) : [e.path]), e.file, e.script];
  const history = (paths, where) => paths.filter(Boolean).map((path) => ({
    label: `History of ${leaf(path)}`,
    run: () => show({ file: { path, ...where }, rev: null }),
  }));
  // A vault write from a row's menu; one that moves something to the Trash asks first.
  const vaultItem = (label, name, args, ask) => ({
    label,
    run: () => (ask ? confirm(label, ask, () => act(name, args)) : act(name, args)),
  });

  const harnessSections = () => {
    const scope = s.scope === "global" || !dir ? "global" : dir;
    return (data.harness?.value?.blocks || []).map((b) => ({
      title: `${b.scope || ""}  ${leaf(b.path)}`,
      rows: (b.entries || []).map((e) => {
        const menu = [];
        if (s.view === "skills") {
          const args = { path: e.path, scope, harness: s.harness };
          menu.push(e.vault ? vaultItem("Unlink: keep a recorded copy here", "vault_unlink", args)
            : vaultItem("Move into the vault", "vault_add", args,
              `Move ${e.path} into the vault? kennel links it back and moves the original folder to the Trash.`));
        }
        menu.push(...history(entryFiles(e), { section: s.view, scope, harness: s.harness }));
        return { cells: entryCells(s.view, e), menu };
      }),
    }));
  };

  // `kennel vault ls --json`: skills and snippets are {name, item, path, files}; copies are {path, item, rev, head,
  // behind}, a copy behind when the vault has a newer commit of its item.
  const vaultSections = () => {
    const v = data.vault?.value || {}, harness = s.harness;
    // Where Copy puts a skill: the first skills folder of this project's block for the chosen harness.
    const into = dir && (data.skills?.value?.blocks || []).find((b) => b.scope === "project" && b.dirs?.[0])?.dirs[0];
    const hname = HARNESSES.find((h) => h[0] === harness)[1];
    const items = (list, kind) => (list || []).map((e) => {
      const menu = [];
      if (kind === "skill") {
        menu.push(vaultItem(`Install for ${hname} globally`, "vault_install", { item: e.item, harness, project: "" }));
        if (dir) menu.push(vaultItem(`Install for ${hname} in this project`, "vault_install", { item: e.item, harness, project: dir }));
        if (into) menu.push(vaultItem(`Copy into this project's ${hname} skills`, "vault_copy",
          { item: e.item, path: `${into}/${leaf(e.item)}`, scope: dir, harness }));
      }
      menu.push(vaultItem("Remove from the vault", "vault_rm", { item: e.item },
        `Remove ${e.item} from the vault? kennel moves it to the Trash, and refuses while a link points at it.`));
      const paths = kind === "skill" ? (e.files || []).map((p) => `${e.path}/${p}`) : [e.path];
      menu.push(...history(paths, { section: "vault", scope: "", harness: "" }));
      return { cells: { name: cell(e.name || e.item), detail: cell(e.files ? `${e.files.length} files` : ""), where: muted(e.path) }, menu };
    });
    const copies = (v.copies || []).map((e) => {
      const [state, tone] = !e.head ? ["item gone from the vault", "bad"] : e.behind ? [`behind ${e.head.slice(0, 7)}`, "warn"] : ["current", "ok"];
      return {
        cells: { name: cell(e.item), detail: cell(state, { tone }), where: muted(e.path) },
        menu: e.behind ? [vaultItem("Update to the vault's commit", "vault_update", { path: e.path })] : [],
      };
    });
    return [{ title: "Skills", rows: items(v.skills, "skill") }, { title: "Snippets", rows: items(v.snippets, "snippet") },
      { title: "Copies", rows: copies }];
  };

  const doctorSections = () => {
    const sections = [];
    let rows = [], title = null;
    const close = () => { if (title) sections.push({ title, rows }); rows = []; };
    for (const l of lines("doctor")) {
      const m = l.match(/^(\S+)\s\s+(.*)$/);
      if (m) rows.push({ cells: { check: cell(m[2], { mono: true }), status: cell(m[1], { tone: m[1] === "ok" ? "ok" : "bad" }) }, menu: [] });
      // An indented line with no status is kennel's note for a part with nothing to check, `(no [hooks] opt-in)`.
      else if (/^\s/.test(l)) rows.push({ cells: { check: cell(l.trimStart(), { tone: "muted" }), status: cell("") }, menu: [] });
      else if (l !== "") { close(); title = l; }
    }
    close();
    return sections;
  };

  // ───────────────────────────── the table ─────────────────────────────

  // Columns are [key, label, width]; a null width takes what is left. A header click sorts, a header drag moves the
  // column and a drag on its right edge resizes it.
  const table = (id, columns, sections, empty) => {
    const order = orders[id] || [];
    const rank = (c) => { const i = order.indexOf(c[0]); return i < 0 ? order.length : i; };
    const cols = [...columns].sort((a, b) => rank(a) - rank(b));
    const sort = sorts[id];
    const menus = sections.some((sec) => sec.rows.some((r) => r.menu?.length));
    const template = () => cols.map(([key, , w]) => {
      const px = widths[id]?.[key] ?? w;
      return px ? `minmax(0, ${px}px)` : "minmax(90px, 1fr)";
    }).join(" ") + (menus ? " var(--hit)" : "");
    const root = el("div", { className: "table", role: "table" });
    root.style.setProperty("--cols", template());
    const head = el("div", { className: "tr head", role: "row" });
    for (const [key, label] of cols) {
      const arrow = sort?.key === key ? (sort.asc ? " ↑" : " ↓") : "";
      const th = el("div", { className: "th", role: "columnheader" },
        el("button", { type: "button", title: `Sort by ${label || "status"}`, onclick: () => {
          sorts[id] = { key, asc: !(sort?.key === key && sort.asc) };
          render();
        } }, (label || "Status") + arrow));
      th.draggable = matchMedia("(pointer: fine)").matches;
      th.addEventListener("dragstart", (e) => e.dataTransfer.setData("text/plain", key));
      th.addEventListener("dragover", (e) => { e.preventDefault(); th.classList.add("over"); });
      th.addEventListener("dragleave", () => th.classList.remove("over"));
      th.addEventListener("drop", (e) => {
        e.preventDefault();
        const from = e.dataTransfer.getData("text/plain"), keys = cols.map((c) => c[0]);
        if (from === key || !keys.includes(from)) return th.classList.remove("over");
        const to = keys.indexOf(key);
        keys.splice(keys.indexOf(from), 1);
        keys.splice(to, 0, from);
        orders[id] = keys;
        render();
      });
      const grip = el("span", { className: "grip", ariaHidden: "true" });
      grip.addEventListener("pointerdown", (e) => {
        e.preventDefault();
        const x = e.clientX, from = th.offsetWidth;
        grip.setPointerCapture(e.pointerId);
        const move = (m) => {
          (widths[id] ||= {})[key] = Math.max(40, from + m.clientX - x);
          root.style.setProperty("--cols", template());
        };
        grip.addEventListener("pointermove", move);
        grip.addEventListener("lostpointercapture", () => grip.removeEventListener("pointermove", move), { once: true });
      });
      th.append(grip);
      head.append(th);
    }
    if (menus) head.append(el("div", { className: "th blank" }));
    root.append(head);
    let count = 0;
    for (const sec of sections) {
      let rows = sec.rows;
      if (sort) {
        const text = (r) => String(r.cells[sort.key]?.text ?? "");
        rows = [...rows].sort((a, b) => (sort.asc ? 1 : -1) * text(a).localeCompare(text(b), undefined, { numeric: true }));
      }
      if (sec.title) root.append(el("div", { className: "section" }, `${sec.title}  ${rows.length}`));
      for (const r of rows) {
        count++;
        const row = el("div", { className: "tr row", role: "row" });
        for (const [key] of cols) {
          const c = r.cells[key] || cell("");
          row.append(el("div", { role: "cell", title: c.text,
            className: `td${c.mono ? " mono" : ""}${c.tone ? ` tone-${c.tone}` : ""}` }, String(c.text)));
        }
        if (r.menu?.length) {
          const more = icon("more", "Actions", (e) => { e.stopPropagation(); menu(r, more.getBoundingClientRect()); }, "bare more");
          row.append(more);
          row.addEventListener("contextmenu", (e) => { e.preventDefault(); menu(r, { right: e.clientX, bottom: e.clientY, left: e.clientX }); });
        } else if (menus) row.append(el("span"));
        if (r.open) {
          row.classList.add("tap");
          row.tabIndex = 0;
          row.addEventListener("click", r.open);
          row.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.target === row) r.open(); });
        }
        root.append(row);
      }
    }
    if (!count) root.append(el("div", { className: "empty" }, empty));
    return root;
  };

  // ───────────────────────────── menus and the confirmation ─────────────────────────────

  const narrow = () => matchMedia("(max-width: 499px)").matches;
  const closeMenu = () => { $("menu").hidden = true; };
  const sheet = (title, ...kids) => {
    $("sheet-title").textContent = title;
    $("sheet-body").replaceChildren(...kids);
    wheelSheet.open("sheet");
  };
  const menu = (row, at) => {
    const items = row.menu.map((m) => el("button", { type: "button", role: "menuitem", onclick: () => {
      closeMenu();
      if (narrow()) $("sheet").close();
      m.run();
    } }, m.label));
    if (narrow()) return sheet(Object.values(row.cells)[0].text, ...items);
    const box = $("menu");
    box.replaceChildren(...items);
    box.hidden = false;
    const w = box.offsetWidth, h = box.offsetHeight;
    box.style.left = `${Math.max(8, Math.min(innerWidth - w - 8, at.right - w > 8 && at.left !== at.right ? at.right - w : at.left))}px`;
    box.style.top = `${Math.max(8, Math.min(innerHeight - h - 8, at.bottom))}px`;
    items[0].focus({ preventScroll: true });
  };
  const confirm = (label, ask, yes) => sheet("", el("p", {}, ask),
    el("button", { type: "button", className: "destructive", onclick: () => { $("sheet").close(); yes(); } }, label),
    el("button", { type: "button", onclick: () => wheelSheet.close("sheet") }, "Cancel"));

  document.addEventListener("pointerdown", (e) => { if (!$("menu").contains(e.target)) closeMenu(); });
  document.addEventListener("keydown", (e) => {
    const box = $("menu");
    if (box.hidden) return;
    if (e.key === "Escape") closeMenu();
    // The arrows move within the menu only: a focused field or select outside it keeps them.
    else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && box.contains(document.activeElement)) {
      e.preventDefault();
      const items = [...box.children], i = items.indexOf(document.activeElement);
      items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length].focus();
    }
  });
  addEventListener("blur", closeMenu);
  // The second click of a double click or double tap never picks from what the first one opened.
  let last = { t: -Infinity, x: 0, y: 0 };
  document.addEventListener("click", (e) => {
    if (e.detail === 0) return; // keyboard
    const again = e.detail > 1 || (e.timeStamp - last.t < 500 && Math.hypot(e.clientX - last.x, e.clientY - last.y) < 30);
    if (again && ($("menu").contains(e.target) || $("sheet-body").contains(e.target))) {
      e.stopPropagation();
      e.preventDefault();
      return;
    }
    last = { t: e.timeStamp, x: e.clientX, y: e.clientY };
  }, true);

  // ───────────────────────────── actions ─────────────────────────────

  // What an action answered, as one line for the status text.
  const said = (r) => {
    if (r.error) return r.error;
    const text = ((r.stdout || "") + (r.stderr || "")).trim().replace(/^kennel: /, "");
    return r.code === 0 ? text || "Done." : `exit ${r.code}: ${text}`;
  };
  async function act(action, args) {
    let result;
    try {
      const response = await fetch("../action", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ action, args }) });
      if (!response.ok) throw new Error(`${response.status} ${await response.text()}`);
      result = await response.json();
    } catch (e) {
      result = { error: `${action}: ${e.message}` };
    }
    out = said(result);
    if (action === "route_add" && result.code === 0) s.path = "";
    keep();
    render(true);
  }

  // ───────────────────────────── the views ─────────────────────────────

  const keep = () => localStorage.setItem(saved, JSON.stringify(s));
  const kind = () => (file ? (rev === null ? "log" : "show") : ["routes", "vault", "doctor"].includes(s.view) ? s.view : "harness");

  // A change of view, harness, scope, file or commit: a new stream for what it reads.
  function show(change = {}) {
    if ("file" in change) file = change.file;
    if ("rev" in change) rev = change.rev;
    for (const k of ["view", "harness", "scope"]) if (k in change) s[k] = change[k];
    keep();
    closeMenu();
    const q = new URLSearchParams({ view: s.view, harness: s.harness, scope: s.scope });
    if (file) for (const [k, v] of Object.entries(file)) q.set(k === "path" ? "file" : k, v);
    if (file && rev !== null) q.set("rev", rev);
    data = {};
    source?.close();
    source = new EventSource(`../events?${q}`);
    source.onmessage = (event) => {
      const message = JSON.parse(event.data);
      // A value already on screen is not drawn again: a rebuilt row loses a click that is under way.
      if ("slot" in message && !lost && JSON.stringify(data[message.slot]) === JSON.stringify(message)) return;
      if ("slot" in message) data[message.slot] = message;
      else dir = message.dir;
      lost = false;
      render();
    };
    source.onerror = () => { lost = true; render(); };
    render(true);
    $("content").scrollTop = 0;
  }

  function controls() {
    const k = kind();
    if (k === "log") return [icon("back", "Back", () => show({ file: null, rev: null })), el("span", { className: "text one" }, `History of ${file.path}`),
      icon("now", "Show the file now", () => show({ rev: "" }))];
    if (k === "show") return [icon("back", "Back", () => show({ file: null, rev: null })), el("span", { className: "text one" }, `History of ${file.path}`),
      icon("list", "Commits", () => show({ rev: null })), el("span", { className: "secondary" }, rev === "" ? "now" : `at ${rev.slice(0, 8)}`)];
    const harness = () => select("Harness", HARNESSES, s.harness, (v) => show({ harness: v }));
    if (k === "harness") return [harness(), select("Scope", SCOPES, s.scope, (v) => show({ scope: v })),
      el("span", { className: "text one secondary", id: "home" })];
    if (k === "vault") return [harness(), el("span", { className: "text one secondary", id: "home" })];
    if (k !== "routes") return [];
    const path = el("input", { type: "text", id: "path", ariaLabel: "Path", placeholder: "Path", autocapitalize: "off", autocomplete: "off", spellcheck: false,
      oninput: () => { s.path = path.value; keep(); } });
    const profile = select("Profile", [], "", (v) => { s.profile = v; keep(); });
    profile.id = "profile";
    const permanent = el("input", { type: "checkbox", role: "switch", checked: s.permanent, onchange: () => { s.permanent = permanent.checked; keep(); } });
    return [el("span", { className: "grow" }, path), profile, el("label", { className: "check" }, permanent, "Permanent"),
      icon("add", "Add route", () => act("route_add", { path: path.value, profile: profile.value, permanent: s.permanent }))];
  }

  // What the feeds change inside controls that stay, so typing and an open menu are not interrupted.
  function refresh() {
    const path = $("path"), profile = $("profile"), home = $("home");
    if (path && document.activeElement !== path) path.value = s.path || dir;
    if (profile) {
      const names = parseRoutes(lines("routes")).profiles.map((p) => p.name);
      if ([...profile.options].map((o) => o.value).join("\n") !== names.join("\n")) profile.replaceChildren(...names.map((n) => el("option", { value: n }, n)));
      profile.value = names.includes(s.profile) ? s.profile : names[0] ?? "";
    }
    if (home) {
      const text = kind() === "vault" ? `Vault ${data.vault?.value?.dir || ""}` : data.harness?.value?.scope?.home ? `home ${data.harness.value.scope.home}` : "";
      home.textContent = text;
      home.title = text;
    }
  }

  function notes() {
    const list = [];
    const error = (slot) => { if (data[slot]?.error) list.push(el("p", { className: "error" }, data[slot].error)); };
    if (lost) list.push(el("p", { className: "secondary" }, "Reconnecting…"));
    const k = kind();
    if (k === "routes") {
      if (data.which) {
        const here = lines("which").map((l) => l.match(/^([^\t]+)\t(.*)$/)).filter(Boolean).map((m) => `${m[1]}: ${m[2]}`);
        list.push(el("p", { className: "here" }, `This folder (${leaf(dir)})  ${here.join(" · ")}`));
      }
      error("which");
      error("routes");
    } else error(k);
    return list;
  }

  function content() {
    const k = kind();
    const slot = k === "routes" ? "routes" : k;
    if (!data[slot]) return el("div", { className: "empty" }, "Loading…");
    if (k === "routes") {
      const { routes, profiles } = parseRoutes(lines("routes"));
      return table("routes", [["path", "Path", null], ["profile", "Profile", 90], ["tools", "Tools", 120], ["status", "Status", 160]], [
        { title: "Routes", rows: routes.map((r) => ({
          cells: { path: cell(r.path, { mono: true }), profile: cell(r.profile), tools: cell(r.tools.join(", ")),
            status: cell(r.status, { tone: /IGNORED|EXPIRED/.test(r.status) ? "bad" : "muted" }) },
          // kennel clears a folder whole, so a folder with two rows says both go.
          menu: [{ label: routes.filter((o) => o.path === r.path).length > 1 ? "Remove every route on this folder" : "Remove route",
            run: () => act("route_rm", { path: r.path }) }],
        })) },
        { title: "Profiles", rows: profiles.map((p) => ({ cells: { path: cell(p.name), profile: cell(""), status: cell(p.homes, { tone: "muted" }) } })) },
      ], "No routes.");
    }
    if (k === "harness") return table("harness", [["name", NAME[s.view], 260], ["detail", DETAIL[s.view], null], ["where", "Where", 320]], harnessSections(), "Nothing here.");
    if (k === "vault") return table("vault", [["name", "Item", 260], ["detail", "State", 160], ["where", "Where", null]], vaultSections(), "The vault is empty.");
    if (k === "doctor") return table("doctor", [["check", "Check", null], ["status", "", 60]], doctorSections(), "kennel doctor printed nothing.");
    if (k === "log") return table("log", [["commit", "Commit", 90], ["date", "Date", 140], ["subject", "Subject", null]], [{ title: "Commits",
      rows: (data.log.value || []).map((c) => ({
        cells: { commit: cell(c.short, { mono: true }), date: cell((c.date || "").slice(0, 16).replace("T", " ")), subject: cell(c.subject) },
        open: () => show({ rev: c.commit }),
      })) }], "No commit touched this file.");
    return el("pre", { className: "file" }, data.show.value || "");
  }

  // `rebuild` draws the controls again; a feed's value only refreshes them.
  let drawn = null;
  function render(rebuild = false) {
    const k = kind();
    for (const b of $("views").children) b.ariaPressed = String(b.dataset.view === s.view);
    if (rebuild || drawn !== k) {
      $("controls").replaceChildren(...controls());
      drawn = k;
    }
    refresh();
    $("notes").replaceChildren(...notes());
    const box = $("content"), top = box.scrollTop;
    box.replaceChildren(content());
    box.scrollTop = top;
    $("out").replaceChildren(el("p", {}, out));
    $("out").title = out;
    $("out").hidden = !out;
  }

  $("views").append(...VIEWS.map(([view, label]) => {
    const b = el("button", { type: "button", className: "chip", onclick: () => show({ view, file: null, rev: null }) }, label);
    b.dataset.view = view;
    return b;
  }));
  show();
})();
