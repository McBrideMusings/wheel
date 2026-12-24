// Wheel's behaviour script for a page: <script src=".wheel/app.js" defer></script>, with
// .wheel/wheel.css for the look. It works by delegation, so markup drawn later behaves the same.
//
//   Sheet   <dialog class="w-sheet" id="x"> holding .w-grabber, .w-sheet-head and a .w-scroll.
//           data-sheet="x" opens it, data-sheet-close closes it, as do Escape, the backdrop and a
//           drag down on its grabber or head. window.wheelSheet.open(id|el) / close(id|el); the
//           dialog's own `close` event says it closed.
//   Swipe   <li class="w-swipe"><button class="w-swipe-action">..</button><div class="w-cell">..</div></li>
//           a drag left shows the action.
//   Zoom    <div class="w-zoom"><img ..></div> pinches, pans, and toggles 1x/2.5x on a double tap.
(() => {
  if (window.wheelSheet) return;
  const reduced = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  // Speed in px/ms over the last 100 ms of samples [time, position].
  const speed = (samples) => {
    const [t1, p1] = samples[samples.length - 1];
    const [t0, p0] = samples.find(([t]) => t1 - t <= 100);
    return t1 > t0 ? (p1 - p0) / (t1 - t0) : 0;
  };

  // Sheet
  const element = (x) => (typeof x === "string" ? document.getElementById(x) : x);
  // Sheets on their way shut, each with what calls the close off.
  const closing = new WeakMap();
  const open = (x) => {
    const sheet = element(x);
    if (!sheet) return;
    const stop = closing.get(sheet);
    if (stop) stop();
    else if (sheet.open) return;
    sheet.style.transform = "";
    sheet.style.removeProperty("--w-dim");
    if (!sheet.open) sheet.showModal();
    // The sheet takes the focus, so no control opens wearing a focus ring; Tab still reaches them.
    if (!sheet.querySelector("[autofocus]")) { sheet.tabIndex = -1; sheet.focus(); }
  };
  const close = (x) => {
    const sheet = element(x);
    if (!sheet || !sheet.open || closing.has(sheet)) return;
    sheet.style.transform = "";
    sheet.style.removeProperty("--w-dim");
    if (reduced()) return sheet.close();
    sheet.classList.add("w-closing");
    const stop = () => {
      clearTimeout(timer);
      sheet.removeEventListener("transitionend", ended);
      sheet.classList.remove("w-closing");
      closing.delete(sheet);
    };
    const done = () => { stop(); sheet.close(); };
    const ended = (e) => e.target === sheet && e.propertyName === "transform" && done();
    const timer = setTimeout(done, 600);
    sheet.addEventListener("transitionend", ended);
    closing.set(sheet, stop);
  };
  window.wheelSheet = { open, close };

  document.addEventListener("click", (e) => {
    const t = e.target;
    if (!(t instanceof Element)) return;
    const opener = t.closest("[data-sheet]");
    if (opener) return open(opener.dataset.sheet);
    const sheet = t.closest("dialog.w-sheet");
    if (!sheet) return;
    if (t.closest("[data-sheet-close]")) return close(sheet);
    // A click on the backdrop arrives as one on the dialog, outside its box.
    const r = sheet.getBoundingClientRect();
    if (t === sheet && (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)) close(sheet);
  });
  // Escape closes with the same motion.
  document.addEventListener("cancel", (e) => {
    if (e.target instanceof Element && e.target.matches("dialog.w-sheet")) { e.preventDefault(); close(e.target); }
  }, true);

  let pull = null;
  document.addEventListener("pointerdown", (e) => {
    const t = e.target;
    if (!(t instanceof Element) || e.button !== 0 || t.closest("button, a, input, select, textarea")) return;
    const sheet = t.closest(".w-grabber, .w-sheet-head")?.closest("dialog.w-sheet");
    if (!sheet || !matchMedia("(max-width: 699px)").matches) return;
    pull = { sheet, id: e.pointerId, y: e.clientY, dy: 0, samples: [[e.timeStamp, 0]] };
    sheet.classList.add("w-dragging");
    t.setPointerCapture(e.pointerId);
  });
  document.addEventListener("pointermove", (e) => {
    if (!pull || e.pointerId !== pull.id) return;
    pull.dy = e.clientY - pull.y;
    pull.samples.push([e.timeStamp, pull.dy]);
    pull.sheet.style.transform = `translateY(${pull.dy < 0 ? pull.dy * 0.2 : pull.dy}px)`;
    pull.sheet.style.setProperty("--w-dim", String(1 - Math.min(1, Math.max(0, pull.dy) / pull.sheet.offsetHeight)));
  });
  const release = (e) => {
    if (!pull || e.pointerId !== pull.id) return;
    const { sheet, dy, samples } = pull;
    pull = null;
    samples.push([e.timeStamp, dy]);
    sheet.classList.remove("w-dragging");
    if (e.type === "pointerup" && (dy > sheet.offsetHeight * 0.4 || (dy > 10 && speed(samples) > 0.5))) return close(sheet);
    sheet.style.transform = "";
    sheet.style.removeProperty("--w-dim");
  };
  document.addEventListener("pointerup", release);
  document.addEventListener("pointercancel", release);

  // Swipe row
  let drag = null, swiped = null, dragged = null;
  const shut = () => { if (swiped) { swiped.style.transform = ""; swiped = null; } };
  document.addEventListener("pointerdown", (e) => {
    const row = e.target instanceof Element ? e.target.closest(".w-swipe") : null;
    dragged = null;
    if (swiped && swiped.parentElement !== row) shut();
    const cell = e.target instanceof Element ? e.target.closest(".w-swipe > .w-cell") : null;
    if (!cell || e.pointerType === "mouse") return;
    const width = cell.parentElement.querySelector(".w-swipe-action")?.offsetWidth ?? 0;
    const from = swiped === cell ? -width : 0;
    if (width) drag = { cell, id: e.pointerId, width, from, x: e.clientX, y: e.clientY, at: from, live: false, samples: [] };
  });
  document.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const dx = e.clientX - drag.x;
    if (!drag.live) {
      if (Math.abs(e.clientY - drag.y) > 8) { drag = null; return; }
      if (Math.abs(dx) < 8) return;
      drag.live = true;
      drag.x = e.clientX;
      drag.cell.classList.add("w-dragging");
      drag.cell.setPointerCapture(e.pointerId);
      return;
    }
    drag.at = Math.min(0, drag.from + dx);
    drag.samples.push([e.timeStamp, drag.at]);
    const past = drag.at + drag.width;
    drag.cell.style.transform = `translateX(${past < 0 ? -drag.width + past * 0.2 : drag.at}px)`;
  });
  const drop = (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const { cell, width, at, live, samples } = drag;
    drag = null;
    if (!live) return;
    cell.classList.remove("w-dragging");
    dragged = cell;
    const v = samples.length ? speed([...samples, [e.timeStamp, at]]) : 0;
    const stays = e.type === "pointerup" && v <= 0.4 && (at < -width / 2 || v < -0.4);
    cell.style.transform = stays ? `translateX(${-width}px)` : "";
    swiped = stays ? cell : swiped === cell ? null : swiped;
  };
  document.addEventListener("pointerup", drop);
  document.addEventListener("pointercancel", drop);
  // The click that ends a drag, or that taps an open row, shuts nothing else and opens nothing.
  document.addEventListener("click", (e) => {
    const t = e.target instanceof Element ? e.target : null;
    const cell = t?.closest(".w-swipe > .w-cell");
    if (cell && (cell === dragged || cell === swiped)) {
      e.preventDefault();
      e.stopPropagation();
      if (cell !== dragged) shut();
      dragged = null;
    } else if (t?.closest(".w-swipe-action")) {
      setTimeout(shut);
    }
  }, true);

  // Zoom
  const views = new WeakMap();
  const view = (img) => views.get(img) ?? views.set(img, { s: 1, x: 0, y: 0 }).get(img);
  const apply = (img) => {
    const v = view(img);
    img.style.transform = `translate(${v.x}px, ${v.y}px) scale(${v.s})`;
    img.parentElement.classList.toggle("w-zoomed", v.s > 1.01);
  };
  // Scale to `s`, keeping the picture point under (cx, cy) where it is.
  const about = (img, s, cx, cy) => {
    const v = view(img), r = img.parentElement.getBoundingClientRect(), k = s / v.s;
    const mx = cx - (r.left + r.width / 2), my = cy - (r.top + r.height / 2);
    v.x = mx - (mx - v.x) * k;
    v.y = my - (my - v.y) * k;
    v.s = s;
  };
  // After a gesture: under 1x goes back to 1x, and a pan leaves no edge of the box empty.
  const settle = (img) => {
    const v = view(img), r = img.parentElement.getBoundingClientRect();
    img.classList.remove("w-dragging");
    if (v.s <= 1.01) v.s = 1, v.x = 0, v.y = 0;
    const mx = Math.max(0, (img.offsetWidth * v.s - r.width) / 2), my = Math.max(0, (img.offsetHeight * v.s - r.height) / 2);
    v.x = Math.max(-mx, Math.min(mx, v.x));
    v.y = Math.max(-my, Math.min(my, v.y));
    apply(img);
  };
  const zoomed = (t) => (t instanceof Element ? t.closest(".w-zoom")?.querySelector("img") : null);
  const toggle = (img, x, y) => {
    if (view(img).s > 1.01) view(img).s = 1;
    else about(img, 2.5, x, y);
    settle(img);
  };
  const pointers = new Map();
  let pinch = null, last = null, tap = 0, moved = 0;
  const measure = () => {
    const [a, b] = [...pointers.values()];
    return b ? { d: Math.hypot(a.x - b.x, a.y - b.y), x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } : { d: 0, ...a };
  };
  document.addEventListener("pointerdown", (e) => {
    const img = zoomed(e.target);
    if (!img || e.button !== 0) return;
    if (pinch !== img) pointers.clear(), moved = 0;
    pinch = img;
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    last = measure();
    img.classList.add("w-dragging");
    if (pointers.size === 2) img.parentElement.classList.add("w-zoomed");
  });
  document.addEventListener("pointermove", (e) => {
    if (!pointers.has(e.pointerId)) return;
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const v = view(pinch), now = measure();
    moved += Math.hypot(now.x - last.x, now.y - last.y);
    if (pointers.size === 2 && last.d) about(pinch, Math.max(0.6, Math.min(8, (v.s * now.d) / last.d)), now.x, now.y);
    if (v.s > 1.01 || pointers.size === 2) {
      v.x += now.x - last.x;
      v.y += now.y - last.y;
      apply(pinch);
    }
    last = now;
  });
  const lift = (e) => {
    if (!pointers.delete(e.pointerId)) return;
    if (pointers.size) { last = measure(); moved += 100; return; }
    settle(pinch);
    if (e.type !== "pointerup" || moved > 10) tap = 0;
    else if (e.timeStamp - tap < 300) toggle(pinch, e.clientX, e.clientY), (tap = 0);
    else tap = e.timeStamp;
    moved = 0;
  };
  document.addEventListener("pointerup", lift);
  document.addEventListener("pointercancel", lift);
  // A trackpad pinch: Chromium sends ctrl+wheel, WebKit on the Mac sends gesture events.
  document.addEventListener("wheel", (e) => {
    const img = zoomed(e.target);
    if (!img || !e.ctrlKey) return;
    e.preventDefault();
    about(img, Math.max(1, Math.min(8, view(img).s * Math.exp(-e.deltaY / 100))), e.clientX, e.clientY);
    settle(img);
  }, { passive: false });
  let grip = 1;
  for (const type of ["gesturestart", "gesturechange", "gestureend"]) {
    document.addEventListener(type, (e) => {
      const img = zoomed(e.target);
      // On a touch screen the pointer events above already do it.
      if (!img || pointers.size) return;
      e.preventDefault();
      if (type === "gesturestart") grip = view(img).s;
      else about(img, Math.max(1, Math.min(8, grip * e.scale)), e.clientX, e.clientY);
      settle(img);
    }, { passive: false });
  }
})();
