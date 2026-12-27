(() => {
  const root = document.getElementById("root");
  let shown = null;
  let pushed = false;

  const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  const dataUrl = (name) => "data/" + String(name).split("/").map(encodeURIComponent).join("/");

  // Where a link or image target goes: an http(s) address stays as written, a path with no scheme is
  // a file in the post's folder (served under data/), a #fragment stays on the page, and any other
  // scheme (javascript:, file:, data:) is refused.
  function target(raw) {
    const t = String(raw).trim();
    if (/^https?:\/\//i.test(t)) return { url: t, remote: true };
    if (t.startsWith("#")) return { url: t, anchor: true };
    if (/^[a-z][a-z0-9+.-]*:/i.test(t) || t.startsWith("//") || t.split(/[?#]/)[0].split("/").includes("..")) return null;
    const m = t.match(/^([^?#]*)(.*)$/);
    let path = m[1];
    while (path.startsWith("./")) path = path.slice(2);
    return path ? { url: dataUrl(path) + m[2] } : null;
  }

  // Markdown is drawn by marked (vendored beside this page as marked.umd.js). Raw HTML is shown as text,
  // except the <details>, <details open> and <summary> tags and their closing tags, which make a
  // collapsible section; a link or image whose target is refused is drawn as its text, and an image
  // opens the lightbox. Videos use their native inline controls instead.
  const collapsible = /&lt;(\/?)(details|summary)&gt;|&lt;details open&gt;/g;
  marked.use({
    gfm: true,
    renderer: {
      html({ text }) { return esc(text).replace(collapsible, (tag, close, name) => name ? `<${close}${name}>` : "<details open>"); },
      link({ href, tokens }) {
        const body = this.parser.parseInline(tokens);
        const t = target(href);
        return t && !t.anchor ? `<a href="${esc(t.url)}"${t.remote ? ' rel="noopener"' : ""}>${body}</a>` : body;
      },
      image({ href, text }) {
        const t = target(href);
        if (!t || t.anchor) return esc(text);
        if (/\.(mp4|webm|mov)$/i.test(href.split(/[?#]/)[0])) {
          return `<video src="${esc(t.url)}" aria-label="${esc(text || href)}" autoplay loop muted playsinline controls></video>`;
        }
        return `<button type="button" class="thumb" data-lightbox data-src="${esc(t.url)}" data-cap="${esc(text)}"><img src="${esc(t.url)}" alt="${esc(text || href)}"></button>`;
      },
      code({ text, lang }) {
        const tag = (lang || "").match(/^[\w+-]+/);
        return `<pre><code${tag ? ` class="language-${esc(tag[0])}"` : ""}>${esc(text)}</code></pre>`;
      }
    }
  });

  function notice(message) {
    root.innerHTML = `<div class="notice" role="alert">${esc(message)}</div>`;
    if (window.wheelLightbox) wheelLightbox.close(true);
  }

  function accept(value) {
    if (typeof value !== "string") { notice("This post's markdown was replaced by something that is not text. Send it with `wheel artifact data <pane> index.md`."); return; }
    if (value === shown) return;
    shown = value;
    const reopen = window.wheelLightbox ? wheelLightbox.key() : null;
    if (!value.trim()) {
      root.innerHTML = `<div class="notice plain">This post has nothing to show yet.</div>`;
    } else {
      const tokens = marked.lexer(value);
      root.innerHTML = marked.parser(tokens);
      // A table keeps the width its words need and scrolls sideways inside this wrapper.
      for (const table of root.querySelectorAll("table")) {
        const wrap = document.createElement("div");
        wrap.className = "table-scroll";
        table.replaceWith(wrap);
        wrap.append(table);
      }
    }
    if (reopen && !wheelLightbox.show(reopen)) wheelLightbox.close(true);
  }

  fetch("data/index.md", { cache: "no-store" })
    .then((r) => {
      if (!r.ok) throw new Error(r.status === 404 ? "there is no index.md in this post's folder." : "index.md answered " + r.status + ".");
      return r.text();
    })
    .then((text) => { if (!pushed) accept(text); })
    .catch((e) => { if (!pushed) notice("Cannot show the post: " + e.message); });

  // .wheel/client.js did not load: the post still shows, it just gets no live updates.
  if (window.wheel) window.wheel.onData((value) => { pushed = true; accept(value); });
})();
