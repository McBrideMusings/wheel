// Wheel's file links for an artifact page: a click on a link to a file in the page's own folder
// opens that file in a new Wheel browser pane beside this one, and this page stays. A file that can
// run script (HTML, SVG, XML) is refused that way by wheeld, so the link opens here, as without it.
// A page asks for it: <script src=".wheel/links.js"></script>. A link to another site, to a place
// on this page (#id) or to .wheel/ is left alone, as is a click a handler already took.
(() => {
  if (window.wheelLinks) return;
  window.wheelLinks = true;
  const root = location.pathname.replace(/^(\/artifacts\/[^/]+\/).*$/, "$1");
  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0) return;
    const link = event.target.closest && event.target.closest("a[href]");
    if (!link || link.hasAttribute("download")) return;
    const url = new URL(link.href, location.href);
    if (url.origin !== location.origin || !url.pathname.startsWith(root)) return;
    if (url.pathname === location.pathname && url.search === location.search) return;
    const raw = url.pathname.slice(root.length);
    let path = raw;
    try {
      path = decodeURIComponent(raw);
    } catch {} // a lone % is the file's own name
    if (path === "" || path.startsWith(".wheel/")) return;
    event.preventDefault();
    fetch(root + ".wheel/open", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ path }),
    })
      .then(async (response) => {
        if (response.status === 415) location.assign(link.href);
        else if (!response.ok) console.error("wheel links: " + path + ": " + response.status + " " + (await response.text()));
      })
      .catch((e) => console.error("wheel links: " + path + ": " + e));
  });
})();
