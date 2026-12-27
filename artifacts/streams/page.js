  // What wheeld pushes: {groups, runs}. `groups` is `wheel stream ls --json`; `runs` holds, for
  // each group started since wheeld began, {running, file, lines, tail}.
  const list = document.getElementById("list");
  const sub = document.getElementById("sub");
  const status = document.getElementById("status");
  const out = document.getElementById("out");
  const linesView = document.getElementById("lines");
  let groups = [];
  let runs = {};
  let selected = null;
  // The group whose Start or Stop is in flight, and what it is doing.
  let busy = null;

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function say(text, bad) {
    status.className = bad ? "status bad" : "status";
    status.textContent = text;
  }

  function count(n, one, many) {
    return n.toLocaleString() + " " + (n === 1 ? one : many);
  }

  // Each group's card and the parts of it a push changes, by group. A push rebuilds the cards only
  // when the groups or their sources changed; otherwise it updates these in place, so a running
  // group's pushes never replace a button between the press and the release of a click.
  let cards = new Map();
  let built = "";

  function card(g) {
    const box = el("div", "group card");
    const head = el("div", "row head");
    const state = el("span", "state");
    const button = el("button");
    button.type = "button";
    button.addEventListener("click", (e) => {
      e.stopPropagation();
      const now = groups.find((x) => x.group === g.group);
      if (now) (now.running ? stop : start)(g.group);
    });
    head.append(el("span", "name one", g.group), state, button);
    box.append(head);
    for (const s of g.sources) {
      const row = el("div", "row src");
      const cmd = el("span", "cmd one", s.command);
      cmd.title = s.command;
      row.append(el("span", "one", s.name), cmd);
      box.append(row);
      if (s.problem) box.append(el("div", "problem", s.name + ": " + s.problem));
    }
    box.addEventListener("click", () => {
      selected = g.group;
      draw();
    });
    cards.set(g.group, { box, state, button });
    return box;
  }

  function update(g) {
    const { box, state, button } = cards.get(g.group);
    const run = runs[g.group];
    box.classList.toggle("selected", g.group === selected);
    state.classList.toggle("on", g.running);
    if (g.running) {
      state.textContent = "running · " + count(run ? run.lines : 0, "line", "lines");
    } else {
      state.textContent = run ? "stopped · " + count(run.lines, "line", "lines") : "stopped";
    }
    button.className = g.running ? "" : "primary";
    if (busy && busy.group === g.group) {
      button.textContent = busy.what;
      button.disabled = true;
    } else {
      button.textContent = g.running ? "Stop" : "Start";
      button.disabled = !g.running && (g.sources.some((s) => s.problem) || g.sources.length === 0);
    }
    button.setAttribute("aria-label", button.textContent + " " + g.group);
  }

  function draw() {
    sub.textContent = count(groups.length, "group", "groups");
    if (groups.length === 0) {
      built = "";
      cards = new Map();
      list.innerHTML = "";
      const p = el("p", "notice");
      p.innerHTML = 'No streams yet. Add a <code>[streams.&lt;name&gt;]</code> table to this project\'s <code>wheel.toml</code>; the list updates when you save.';
      list.append(p);
      showOutput();
      return;
    }
    // The selected group stays selected while it has lines to show; otherwise the first running
    // group, else the first one started.
    const named = new Set(groups.map((g) => g.group));
    if (!selected || !runs[selected] || !named.has(selected)) {
      const running = groups.find((g) => g.running && runs[g.group]);
      const started = groups.find((g) => runs[g.group]);
      selected = (running || started || {}).group || null;
    }
    const shape = JSON.stringify(groups.map((g) => [g.group, g.origin, g.sources]));
    if (shape !== built) {
      built = shape;
      cards = new Map();
      list.innerHTML = "";
      for (const [machine, title] of [[false, "This project"], [true, "This machine"]]) {
        const mine = groups.filter((g) => (g.origin === "machine") === machine);
        if (mine.length === 0) continue;
        const heading = el("div", "heading", title + " ");
        heading.append(el("span", "n", String(mine.length)));
        const box = el("div", "cards");
        box.append(...mine.map(card));
        list.append(heading, box);
      }
    }
    groups.forEach(update);
    showOutput();
  }

  // The selected group's lines, newest at the bottom; it follows new lines unless the person has
  // scrolled up.
  function showOutput() {
    const run = selected && runs[selected];
    out.hidden = !run;
    if (!run) return;
    document.getElementById("out-name").textContent = selected;
    const shown = run.tail.length < run.lines ? "last " + run.tail.length.toLocaleString() + " of " : "";
    document.getElementById("out-n").textContent = shown + count(run.lines, "line", "lines") + (run.running ? "" : " · stopped");
    document.getElementById("file").textContent = run.file;
    document.getElementById("file").title = run.file;
    const text = run.tail.join("\n");
    if (linesView.textContent === text) return;
    const atEnd = linesView.scrollTop + linesView.clientHeight >= linesView.scrollHeight - 4;
    linesView.textContent = text;
    if (atEnd) linesView.scrollTop = linesView.scrollHeight;
  }

  function receive(value) {
    if (!value || !Array.isArray(value.groups)) return;
    groups = value.groups;
    runs = value.runs || {};
    draw();
  }

  async function copy(text, button) {
    try {
      await navigator.clipboard.writeText(text);
    } catch (e) {
      // A page the clipboard API refuses still copies through a selection, inside the click.
      const area = el("textarea");
      area.value = text;
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.append(area);
      area.select();
      const ok = document.execCommand("copy");
      area.remove();
      if (!ok) {
        say("Copying failed: " + (e.message || e), true);
        return;
      }
    }
    button.classList.add("done");
    say("Copied " + (button.id === "copy" ? count(text ? text.split("\n").length : 0, "line", "lines") : "the file path") + ".");
  }

  async function act(group, args, doing) {
    busy = { group, what: doing };
    say(doing.replace("…", "") + " " + group + "…");
    draw();
    let failed = null;
    try {
      const reply = await window.wheel.run({ command: 'wheel stream ' + args + ' "$GROUP"', cwd: "/", env: { GROUP: group } });
      if (reply.exit !== undefined && reply.exit !== 0) failed = (reply.output || "exit " + reply.exit).trim();
    } catch (e) {
      failed = String(e.message || e);
    }
    busy = null;
    if (failed !== null) {
      say(group + (args === "start" ? " did not start:\n" : " did not stop:\n") + failed, true);
    } else {
      say("");
      if (args === "start") selected = group;
    }
    draw();
  }
  const start = (group) => act(group, "start", "Starting…");
  const stop = (group) => act(group, "stop", "Stopping…");

  // Reload lists the groups again through the CLI, for a change wheeld could not watch.
  async function reload() {
    try {
      const reply = await window.wheel.run({ command: "wheel stream ls --json", cwd: "/" });
      if (reply.exit !== undefined && reply.exit !== 0) {
        say("Listing the streams failed (exit " + reply.exit + "):\n" + (reply.output || ""), true);
        return;
      }
      groups = JSON.parse(reply.output);
      draw();
    } catch (e) {
      say("Listing the streams failed: " + (e.message || e), true);
    }
  }

  document.getElementById("copy").addEventListener("click", (e) => copy(linesView.textContent, e.currentTarget));
  document.getElementById("copy-file").addEventListener("click", (e) => copy(document.getElementById("file").textContent, e.currentTarget));
  document.getElementById("reload").addEventListener("click", reload);
  if (window.wheel) {
    window.wheel.onData(receive);
  } else {
    list.innerHTML = "";
    list.append(el("p", "notice bad", "The page channel (.wheel/client.js) did not load, so this page cannot reach wheeld."));
  }
