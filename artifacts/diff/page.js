  // The review goes back with wheel.set("review", {comments, note}); the agent reads it with
  // `wheel artifact state <pane> review --wait`. Each comment is
  // {patch, path, side: "old"|"new", startLine, endLine, snippet, body}.
  const out = document.getElementById("out");
  const comments = [];
  let pick = null; // {file, side, start, end}
  let editing = null; // the comment being written: {file, side, start, end, text}
  const LINES = 20; // lines one "Show" reveals
  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }
  function notice(text, bad) { out.append(el("div", "notice" + (bad ? " bad" : ""), text)); }
  // Splits one patch into files and numbers each line, old and new, from its hunk headers.
  function parse(text) {
    const files = [];
    let file = null, a = 0, b = 0, left = 0, right = 0, inHunk = false;
    const start = (name) => { file = { name, newPath: null, rows: [], add: 0, del: 0, hunks: 0 }; files.push(file); a = 0; b = 0; left = 0; right = 0; inHunk = false; };
    for (const line of text.replace(/\r\n/g, "\n").split("\n")) {
      if (line.startsWith("diff --git ")) {
        start(line.replace(/^diff --git a\/(.*) b\/.*$/, "$1"));
        file.rows.push({ kind: "meta", text: line });
        continue;
      }
      if (!file || (!inHunk && file.hunks > 0 && line.startsWith("--- "))) start("");
      if (line.startsWith("@@")) {
        const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))?/.exec(line);
        const hunk = { kind: "hunk", text: line };
        if (m) {
          a = +m[1]; left = m[2] === undefined ? 1 : +m[2]; b = +m[3]; right = m[4] === undefined ? 1 : +m[4];
          Object.assign(hunk, { oldStart: a, oldLen: left, newStart: b, newLen: right });
        }
        inHunk = true;
        file.hunks++;
        file.rows.push(hunk);
      } else if (!inHunk && /^(\+\+\+|---) /.test(line)) {
        if (line.startsWith("+++ ")) {
          const path = line.slice(4).split("\t")[0].replace(/^b\//, "");
          if (path !== "/dev/null") file.newPath = path;
          if (!file.name) file.name = path;
        }
        file.rows.push({ kind: "meta", text: line });
      } else if (!inHunk) {
        if (line !== "") file.rows.push({ kind: "meta", text: line });
      } else if (line.startsWith("+")) {
        file.add++;
        right--;
        file.rows.push({ kind: "add", b: b++, text: line });
      } else if (line.startsWith("-")) {
        file.del++;
        left--;
        file.rows.push({ kind: "del", a: a++, text: line });
      } else if (line.startsWith(" ")) {
        file.rows.push({ kind: "ctx", a: a++, b: b++, text: line });
        left--;
        right--;
      } else if (line !== "") {
        file.rows.push({ kind: "meta", text: line });
      }
      if (inHunk && left <= 0 && right <= 0 && !line.startsWith("@@") && !line.startsWith("\\")) inHunk = false;
    }
    return files.filter((f) => f.rows.length);
  }
  // The new file's lines, when the snapshot holds it and agrees with every line the patch shows on
  // the new side; otherwise null, and the file shows only its hunks.
  function linesOf(f, snapshot) {
    const text = f.newPath && snapshot[f.newPath];
    if (typeof text !== "string") return null;
    const lines = text.split("\n");
    if (lines[lines.length - 1] === "") lines.pop();
    for (const r of f.rows) {
      if ((r.kind === "add" || r.kind === "ctx") && lines[r.b - 1] !== r.text.slice(1)) return null;
    }
    return lines;
  }
  // The unchanged stretches around the hunks, in new-file lines: before the first, between two,
  // and after the last, each with the old line number's offset from the new one.
  function gapsOf(f) {
    f.gaps = [];
    if (!f.lines) return;
    let next = 1, offset = 0;
    for (const r of f.rows) {
      if (r.kind !== "hunk" || r.newStart === undefined) continue;
      const firstNew = r.newLen > 0 ? r.newStart : r.newStart + 1;
      const firstOld = r.oldLen > 0 ? r.oldStart : r.oldStart + 1;
      r.gap = { from: next, to: firstNew - 1, offset: firstOld - firstNew, top: 0, bottom: 0, lead: next === 1 };
      f.gaps.push(r.gap);
      next = firstNew + r.newLen;
      offset = firstOld + r.oldLen - next;
    }
    f.tail = { from: next, to: f.lines.length, offset, top: 0, bottom: 0, trail: true };
  }
  function lineOf(r, side) { return side === "old" ? r.a : r.b; }
  function sideOf(r) { return r.kind === "del" ? "old" : "new"; }
  function within(r, f, sel) {
    if (!sel || sel.file !== f) return false;
    const n = lineOf(r, sel.side);
    return n !== undefined && n >= sel.start && n <= sel.end && (sel.side === "new" ? r.kind !== "del" : r.kind !== "add");
  }
  // The rows to draw for one file: the patch's, with each gap's revealed lines around a gap row.
  function rowsOf(f) {
    const rows = [];
    const reveal = (gap) => {
      const ctx = (n) => ({ kind: "ctx", a: n + gap.offset, b: n, text: " " + f.lines[n - 1] });
      const hidden = gap.to - gap.from + 1 - gap.top - gap.bottom;
      for (let n = gap.from; n < gap.from + gap.top; n++) rows.push(ctx(n));
      if (hidden > 0) rows.push({ kind: "gap", gap, hidden });
      for (let n = gap.to - gap.bottom + 1; n <= gap.to; n++) rows.push(ctx(n));
    };
    for (const r of f.rows) {
      if (r.gap && r.gap.to >= r.gap.from) reveal(r.gap);
      rows.push(r);
    }
    if (f.tail && f.tail.to >= f.tail.from) reveal(f.tail);
    return rows;
  }
  function snippetOf(f, sel) {
    return rowsOf(f).filter((r) => within(r, f, sel)).map((r) => r.text.slice(1)).join("\n");
  }
  function where(c) {
    return c.path + (c.side === "old" ? " (old) " : " ") + (c.startLine === c.endLine ? c.startLine : c.startLine + "–" + c.endLine);
  }
  function gapRow(f, gap, hidden) {
    const row = el("div", "gap");
    row.append(el("span", null, "⋯ " + hidden + " unchanged line" + (hidden === 1 ? "" : "s")));
    const show = (n) => {
      if (gap.lead) gap.bottom += n;
      else if (gap.trail) gap.top += n;
      else { const up = Math.ceil(n / 2); gap.top += up; gap.bottom += n - up; }
      drawFile(f);
    };
    if (hidden > LINES) {
      const more = el("button", null, "Show " + LINES);
      more.type = "button";
      more.onclick = () => show(LINES);
      row.append(more);
    }
    const all = el("button", null, "Show all");
    all.type = "button";
    all.onclick = () => show(hidden);
    row.append(all);
    return row;
  }
  function cardFor(c) {
    const card = el("div", "card");
    const head = el("div", "where");
    head.append(el("span", null, where(c)));
    const remove = el("button", null, "Delete");
    remove.type = "button";
    remove.onclick = () => { comments.splice(comments.indexOf(c), 1); drawFile(c.file); counted(); };
    head.append(remove);
    card.append(head, el("div", "body", c.body));
    return card;
  }
  function editor(f) {
    const sel = editing;
    const card = el("div", "card");
    card.append(el("div", "where", where({ path: f.newPath || f.name, side: sel.side, startLine: sel.start, endLine: sel.end })));
    const text = el("textarea");
    text.setAttribute("aria-label", "Comment");
    text.value = sel.text || "";
    text.addEventListener("input", () => { sel.text = text.value; });
    const actions = el("div", "actions");
    const cancel = el("button", null, "Cancel");
    cancel.type = "button";
    cancel.onclick = () => { editing = null; pick = null; drawFile(f); };
    const save = el("button", null, "Comment");
    save.type = "button";
    save.onclick = () => {
      const body = text.value.trim();
      if (!body) return text.focus();
      comments.push({ file: f, patch: f.patch, path: f.newPath || f.name, side: sel.side, startLine: sel.start, endLine: sel.end, snippet: snippetOf(f, sel), body });
      editing = null;
      pick = null;
      drawFile(f);
      counted();
    };
    text.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.metaKey) save.onclick(); if (e.key === "Escape") cancel.onclick(); });
    actions.append(cancel, save);
    card.append(text, actions);
    setTimeout(() => text.focus());
    return card;
  }
  // A click on a line's + picks it; a shift-click on another line of the same file and side
  // stretches the pick to it. Either opens the comment box under the pick's last line.
  function choose(f, r, extend) {
    const side = sideOf(r), n = lineOf(r, side);
    if (extend && pick && pick.file === f && pick.side === side) {
      pick = { file: f, side, start: Math.min(pick.start, n), end: Math.max(pick.end, n) };
    } else {
      pick = { file: f, side, start: n, end: n };
    }
    const others = [editing && editing.file].filter((x) => x && x !== f);
    // The words typed so far stay when the pick moves.
    editing = { ...pick, text: editing ? editing.text : "" };
    drawFile(f);
    others.forEach(drawFile);
  }
  function drawFile(f) {
    const body = f.body;
    body.textContent = "";
    const rows = rowsOf(f);
    const last = (side, n) => {
      let at = -1;
      rows.forEach((r, i) => { if (r.kind !== "gap" && r.kind !== "hunk" && r.kind !== "meta" && lineOf(r, side) === n && (side === "new" ? r.kind !== "del" : r.kind !== "add")) at = i; });
      return at;
    };
    const after = new Map();
    const put = (i, node) => { if (!after.has(i)) after.set(i, []); after.get(i).push(node); };
    for (const c of comments.filter((c) => c.file === f)) put(last(c.side, c.endLine), cardFor(c));
    if (editing && editing.file === f) put(last(editing.side, editing.end), editor(f));
    rows.forEach((r, i) => {
      if (r.kind === "gap") {
        body.append(gapRow(f, r.gap, r.hidden));
      } else {
        const row = el("div", "row " + r.kind + (within(r, f, editing) ? " picked" : ""));
        const g = el("span", "g");
        if (r.kind === "add" || r.kind === "del" || r.kind === "ctx") {
          const plus = el("button", null, "+");
          plus.type = "button";
          plus.title = "Comment on this line; shift-click another to comment on the lines between";
          plus.setAttribute("aria-label", "Comment on line " + lineOf(r, sideOf(r)));
          plus.onclick = (e) => choose(f, r, e.shiftKey);
          g.append(plus);
        }
        const n = el("span", "n", r.kind === "del" ? r.a : r.b === undefined ? "" : r.b);
        row.append(g, n, el("span", "t", r.text));
        body.append(row);
      }
      for (const node of after.get(i) || []) body.append(node);
    });
    for (const node of after.get(-1) || []) body.append(node);
  }
  function draw(name, files, snapshot) {
    for (const f of files) {
      f.patch = name;
      f.lines = linesOf(f, snapshot);
      gapsOf(f);
      const section = el("section");
      const head = el("h2");
      const count = el("span", "count");
      count.append(el("span", "add", "+" + f.add), " ", el("span", "del", "−" + f.del));
      head.append(el("span", null, f.name || name), count);
      f.body = el("div", "scroll");
      section.append(head, f.body);
      out.append(section);
      drawFile(f);
    }
  }
  const status = (text, kind) => { const s = document.getElementById("status"); s.textContent = text; s.className = "status " + (kind || ""); };
  function counted() {
    document.getElementById("count").textContent = comments.length + " comment" + (comments.length === 1 ? "" : "s");
    status("");
  }
  document.getElementById("send").onclick = async () => {
    const review = {
      comments: comments.map(({ patch, path, side, startLine, endLine, snippet, body }) => ({ patch, path, side, startLine, endLine, snippet, body })),
      note: document.getElementById("note").value.trim(),
    };
    try {
      if (!window.wheel) throw new Error("this page is not open in Wheel");
      await window.wheel.set("review", review);
      status("Sent", "ok");
    } catch (e) {
      status(e.message, "bad");
    }
  };
  (async () => {
    let names;
    try {
      const response = await fetch("data/");
      if (!response.ok) throw new Error("data/ answered " + response.status);
      names = await response.json();
    } catch (e) {
      return notice("This page draws a post: a folder holding .patch or .diff files. " + e.message, true);
    }
    const patches = names.filter((n) => /\.(patch|diff)$/.test(n));
    if (!patches.length) return notice("The post holds no .patch or .diff file.", true);
    let snapshot = {};
    if (names.includes("snapshot.json")) {
      try {
        const response = await fetch("data/snapshot.json");
        if (response.ok) snapshot = (await response.json()).files || {};
      } catch (e) {
        notice("snapshot.json: " + e.message + "; the files show only their hunks.");
      }
    }
    for (const name of patches) {
      const response = await fetch("data/" + encodeURIComponent(name));
      if (!response.ok) { notice(name + ": " + response.status, true); continue; }
      const files = parse(await response.text());
      if (!files.length) notice(name + " is empty.");
      draw(name, files, snapshot);
    }
    document.getElementById("bar").hidden = false;
  })();
