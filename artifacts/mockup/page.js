(() => {
  const $ = (id) => document.getElementById(id);
  // Widths are the author's call: the page names the ones its design is for, as pixels in
  // `data-mockup-widths="390 1280"` on any element. With none named there is no Width control and the page fills the frame.
  let WIDTHS = [];
  const THEMES = [["System", "system"], ["Light", "light"], ["Dark", "dark"]];
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));

  let cells = [];            // {id, variant, state}
  let cur = null;            // the shown cell's id
  let theme = "system";
  let width = 0;
  let picked = null;         // {variant, at}: the last Send
  let frame = null;
  const orig = new WeakMap(); // media rule -> its original mediaText

  function seg(el, items, isOn, onPick) {
    el.innerHTML = items.map(([label, value], i) => `<button type="button" data-i="${i}" aria-pressed="${isOn(value)}">${esc(label)}</button>`).join("");
    el.onclick = (e) => { const b = e.target.closest("button"); if (b) onPick(items[+b.dataset.i][1]); };
  }
  const variants = () => [...new Set(cells.map((c) => c.variant))];
  const current = () => cells.find((c) => c.id === cur);

  function paintControls() {
    const vs = variants();
    $("g-variant").hidden = vs.length < 2;
    seg($("variants"), vs.map((v) => [v, v]), (v) => current() && current().variant === v, (v) => {
      const same = cells.find((c) => c.variant === v && c.state === (current() || {}).state) || cells.find((c) => c.variant === v);
      show(same.id);
    });
    const states = cells.filter((c) => current() && c.variant === current().variant);
    $("g-state").hidden = states.length < 2 && !(states[0] && states[0].state);
    seg($("states"), states.map((c) => [c.state || "Default", c.id]), (id) => id === cur, show);
    seg($("themes"), THEMES, (v) => v === theme, (v) => { theme = v; applyTheme(); paintControls(); });
    $("g-width").hidden = WIDTHS.length === 0;
    seg($("widths"), [["Fit", 0], ...WIDTHS.map((w) => [`${w}`, w])], (w) => w === width, (w) => { width = w; applyWidth(); paintControls(); });
    paintBar();
  }

  // A spike prototype (`data-at-kind="prototype"`) runs live in the frame: its variants are templates
  // the page mounts itself, chosen by `?v=N`, and its own Tweaks panel is hidden (`?tweaks=0`).
  let proto = false;
  const protoSrc = (n) => "data/mockup.html?tweaks=0&v=" + n;

  function show(id) {
    cur = id;
    if (proto) {
      const n = cells.findIndex((c) => c.id === id) + 1;
      if (frame && frame.contentWindow && !frame.src.endsWith("&v=" + n)) frame.src = protoSrc(n);
    } else if (frame && frame.contentWindow) frame.contentWindow.location.hash = id;
    fit();
    paintControls();
  }

  function fit() {
    if (!frame || !frame.contentDocument || !frame.contentDocument.documentElement) return;
    if (proto) { frame.style.height = Math.max(520, window.innerHeight - 200) + "px"; return; }
    frame.style.height = "10px";
    frame.style.height = Math.max(40, frame.contentDocument.documentElement.scrollHeight) + "px";
  }
  function applyWidth() {
    const wrap = document.querySelector(".frame-wrap");
    if (wrap) wrap.style.maxWidth = width ? width + "px" : "none";
    fit();
  }

  // The mockup page answers `prefers-color-scheme` from the system. To show it in a chosen scheme,
  // each such media rule in the frame is turned on or off here, and put back for System.
  function walk(rules, fn) {
    for (const r of rules) {
      if (r.media) fn(r);
      if (r.cssRules) walk(r.cssRules, fn);
    }
  }
  function applyTheme() {
    if (!frame || !frame.contentDocument) return;
    const doc = frame.contentDocument;
    doc.documentElement.style.colorScheme = theme === "system" ? "" : theme;
    for (const sheet of doc.styleSheets) {
      let rules; try { rules = sheet.cssRules; } catch (_) { continue; }
      walk(rules, (r) => {
        if (!orig.has(r)) orig.set(r, r.media.mediaText);
        const text = orig.get(r);
        const m = /prefers-color-scheme:\s*(light|dark)/.exec(text);
        if (!m) return;
        r.media.mediaText = theme === "system" ? text : m[1] === theme ? "all" : "not all";
      });
    }
    fit();
  }

  function paintBar() {
    const bar = $("bar");
    bar.hidden = variants().length < 2;
    const c = current();
    if (!c) return;
    const send = $("send");
    const was = picked && picked.variant === c.variant;
    send.textContent = was ? `Picked ${c.variant}` : `Pick ${c.variant}`;
    send.disabled = !!was;
    $("status").innerHTML = picked
      ? `<span class="ok">Sent ${esc(picked.variant)}</span> at ${new Date(picked.at).toLocaleTimeString()}`
      : "Nothing reaches the agent until you pick.";
  }

  $("send").addEventListener("click", async () => {
    const c = current();
    if (!c) return;
    const note = $("note").value.trim();
    $("send").disabled = true;
    try {
      const summary = `Picked ${c.variant}` + (note ? ": " + note : "");
      await window.wheel.submit({ answers: { pick: c.variant }, note, summary });
      picked = { variant: c.variant, at: Date.now() };
    } catch (e) {
      $("status").innerHTML = `<span class="bad">Not sent: ${esc(e.message)}</span>`;
      $("send").disabled = false;
      return;
    }
    paintBar();
  });

  function notice(text, bad) {
    $("stage").innerHTML = `<div class="notice${bad ? " bad" : ""}">${esc(text)}</div>`;
  }

  async function load() {
    const res = await fetch("data/mockup.html", { cache: "no-store" });
    if (!res.ok) throw new Error(res.status === 404 ? "there is no mockup.html in this post's folder." : "mockup.html answered " + res.status + ".");
    $("stage").innerHTML = '<div class="frame-wrap"><iframe id="f" title="Mockup"></iframe></div>';
    frame = $("f");
    frame.addEventListener("load", () => {
      const doc = frame.contentDocument;
      $("title").textContent = doc.title || "Mockup";
      const named = doc.querySelector("[data-mockup-widths]");
      WIDTHS = named ? named.dataset.mockupWidths.split(/[\s,]+/).map(Number).filter((n) => n > 0) : [];
      proto = doc.documentElement.dataset.atKind === "prototype";
      if (proto) {
        // This page's own Tweaks pill would duplicate the Option tabs above.
        const hide = doc.createElement("style");
        hide.textContent = ".at-twk, .at-twk-pill { display: none !important; }";
        doc.head.appendChild(hide);
        cells = [...doc.querySelectorAll("template[data-variant]")].map((el, i) => ({ id: "v" + (i + 1), variant: el.dataset.variant, state: "" }));
        const n = parseInt(new URLSearchParams(frame.contentWindow.location.search).get("v"), 10) || 1;
        cur = (cells[n - 1] || cells[0] || {}).id;
      } else {
        cells = [...doc.querySelectorAll(".mk-cell")].map((el) => ({ id: el.id, variant: el.dataset.variant || el.id, state: el.dataset.state || "" }));
        const hash = frame.contentWindow.location.hash.slice(1);
        cur = cells.some((c) => c.id === hash) ? hash : (cells[0] && cells[0].id);
      }
      applyTheme();
      applyWidth();
      paintControls();
      new ResizeObserver(fit).observe(doc.documentElement);
    });
    frame.src = protoSrc(1);
  }

  if (!window.wheel) window.wheel = { submit: () => Promise.reject(new Error("the page channel did not load")) };
  paintControls();
  load().catch((e) => notice("Cannot show the post: " + e.message, true));
})();
