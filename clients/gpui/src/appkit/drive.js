// What `wheel pane observe` and the acts read in a browser pane's page (main frame). `observe`
// numbers the page's controls as `<snapshot>:<k>`; an act names one and fails when a later
// observe has replaced the snapshot, so it never lands on a control that moved.
(function () {
  var state = window.__wheelDrive || (window.__wheelDrive = { n: 0, els: [] });
  var CUT = 1024;
  var cut = function (s) { s = (s || "").replace(/\s+/g, " ").trim(); return s.length > CUT ? s.slice(0, CUT) : s; };
  var roleOf = function (e) {
    var explicit = e.getAttribute("role");
    if (explicit) return explicit.split(" ")[0];
    var tag = e.tagName.toLowerCase();
    if (tag === "a") return e.hasAttribute("href") ? "link" : null;
    if (tag === "button" || tag === "summary") return "button";
    if (tag === "select") return "combobox";
    if (tag === "textarea") return "textbox";
    if (tag === "input") {
      var t = (e.getAttribute("type") || "text").toLowerCase();
      if (t === "hidden") return null;
      if (t === "checkbox" || t === "radio") return t;
      if (t === "button" || t === "submit" || t === "reset" || t === "image") return "button";
      if (t === "range") return "slider";
      if (t === "search") return "searchbox";
      return "textbox";
    }
    if (e.isContentEditable && e.parentElement && !e.parentElement.isContentEditable) return "textbox";
    if (e.hasAttribute("tabindex") && Number(e.getAttribute("tabindex")) >= 0) return "generic";
    return null;
  };
  var labelOf = function (e) {
    var a = e.getAttribute("aria-label");
    if (a) return cut(a);
    var by = e.getAttribute("aria-labelledby");
    if (by) {
      var text = by.split(/\s+/).map(function (id) { var n = document.getElementById(id); return n ? n.textContent : ""; }).join(" ");
      if (cut(text)) return cut(text);
    }
    if (e.labels && e.labels.length) return cut(Array.prototype.map.call(e.labels, function (l) { return l.textContent; }).join(" "));
    var tag = e.tagName.toLowerCase();
    if (tag === "input" && ["button", "submit", "reset"].indexOf((e.type || "").toLowerCase()) >= 0 && e.value) return cut(e.value);
    var inner = cut(e.innerText || e.textContent);
    if (inner) return inner;
    return cut(e.getAttribute("alt") || e.getAttribute("title") || e.getAttribute("placeholder") || "");
  };
  // The part of `e`'s box that shows: cut to the viewport and to every clipping ancestor.
  var visible = function (e) {
    var r = e.getBoundingClientRect();
    var box = { l: r.left, t: r.top, r: r.right, b: r.bottom };
    var full = { l: r.left, t: r.top, r: r.right, b: r.bottom };
    var clip = function (c) { box = { l: Math.max(box.l, c.left), t: Math.max(box.t, c.top), r: Math.min(box.r, c.right), b: Math.min(box.b, c.bottom) }; };
    clip({ left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight });
    for (var p = e.parentElement; p && p !== document.documentElement; p = p.parentElement) {
      var s = getComputedStyle(p);
      if (s.overflowX !== "visible" || s.overflowY !== "visible") clip(p.getBoundingClientRect());
    }
    return { full: full, shown: box.r > box.l && box.b > box.t ? box : null };
  };
  var rendered = function (e) {
    var s = getComputedStyle(e);
    if (s.display === "none" || s.visibility === "hidden") return false;
    var r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  var observe = function () {
    state.n += 1;
    state.els = [];
    var out = [];
    var all = document.querySelectorAll("*");
    for (var i = 0; i < all.length; i++) {
      var e = all[i];
      var role = roleOf(e);
      if (!role || !rendered(e)) continue;
      var v = visible(e);
      var item = {
        id: state.n + ":" + state.els.length,
        role: role,
        label: labelOf(e),
        frame: [Math.round(v.full.l * 100) / 100, Math.round(v.full.t * 100) / 100, Math.round((v.full.r - v.full.l) * 100) / 100, Math.round((v.full.b - v.full.t) * 100) / 100]
      };
      if (!v.shown) item.offscreen = true;
      if (typeof e.checked === "boolean" && (role === "checkbox" || role === "radio")) item.checked = e.checked;
      else if (e.getAttribute("aria-checked") === "true" || e.getAttribute("aria-checked") === "false") item.checked = e.getAttribute("aria-checked") === "true";
      if (role === "textbox" || role === "searchbox" || role === "combobox" || role === "slider") {
        item.value = cut(e.isContentEditable ? e.textContent : e.value);
      }
      state.els.push(e);
      out.push(item);
    }
    return JSON.stringify({ snapshot: state.n, width: window.innerWidth, height: window.innerHeight, elements: out, text: document.body ? document.body.innerText : "" });
  };
  // The element `id` names, scrolled into view, and the viewport point to aim at: the middle of
  // its visible part, else the nearest point of it that reaches it.
  var target = function (id) {
    var m = /^(\d+):(\d+)$/.exec(id || "");
    if (!m) return { error: "unknown_element", message: "'" + id + "' is not an element id (<snapshot>:<k>)" };
    if (state.n === 0) return { error: "unknown_element", message: "no snapshot yet; observe first" };
    if (Number(m[1]) !== state.n) return { error: "stale_snapshot", message: "element " + id + " is from snapshot " + m[1] + "; the latest is " + state.n + "; observe again" };
    var e = state.els[Number(m[2])];
    if (!e) return { error: "unknown_element", message: "snapshot " + state.n + " has no element " + id };
    if (!e.isConnected) return { error: "stale_snapshot", message: "element " + id + " has left the page; observe again" };
    e.scrollIntoView({ block: "center", inline: "center" });
    var v = visible(e);
    if (!v.shown) return { error: "unreachable", message: "element " + id + " has no visible area" };
    var cx = (v.shown.l + v.shown.r) / 2, cy = (v.shown.t + v.shown.b) / 2;
    var hit = document.elementFromPoint(cx, cy);
    var point = [cx, cy];
    if (!hit || !(hit === e || e.contains(hit))) {
      var step = 4, found = null;
      for (var y = v.shown.t; y < v.shown.b && !found; y += step) {
        for (var x = v.shown.l; x < v.shown.r; x += step) {
          var h = document.elementFromPoint(x + 0.5, y + 0.5);
          if (h && (h === e || e.contains(h))) { found = [x + 0.5, y + 0.5]; break; }
        }
      }
      if (!found) return { error: "covered", message: "element " + id + " is covered by " + (hit ? hit.tagName.toLowerCase() : "nothing") };
      point = found;
    }
    return { point: point };
  };
  var focus = function (id, replace) {
    var t = target(id);
    if (t.error) return JSON.stringify(t);
    var e = state.els[Number(id.split(":")[1])];
    e.focus();
    if (replace) {
      if (typeof e.select === "function" && (e.tagName === "INPUT" || e.tagName === "TEXTAREA")) e.select();
      else { var r = document.createRange(); r.selectNodeContents(e); var s = getSelection(); s.removeAllRanges(); s.addRange(r); }
    }
    return JSON.stringify({ point: t.point, focused: document.activeElement === e });
  };
  var scroll = function (id, dx, dy) {
    var el = null;
    if (id) {
      var t = target(id);
      if (t.error) return JSON.stringify(t);
      el = state.els[Number(id.split(":")[1])];
      for (; el && el !== document.documentElement; el = el.parentElement) {
        var s = getComputedStyle(el);
        if (((dy && /(auto|scroll)/.test(s.overflowY) && el.scrollHeight > el.clientHeight) || (dx && /(auto|scroll)/.test(s.overflowX) && el.scrollWidth > el.clientWidth))) break;
      }
    }
    var scroller = el && el !== document.documentElement ? el : (document.scrollingElement || document.documentElement);
    scroller.scrollBy(dx, dy);
    return JSON.stringify({ scrolled: [scroller.scrollLeft, scroller.scrollTop] });
  };
  return { observe: observe, target: function (id) { return JSON.stringify(target(id)); }, focus: focus, scroll: scroll };
})()
