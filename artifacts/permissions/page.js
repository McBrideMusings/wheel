const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

// `wheel perm list` carries no request time, so a request's wait runs from the first time this
// page saw it; the first-seen times live in localStorage and survive the reload each refresh causes.
const KEY = 'wheel.permissions.seen';
let seen = {};
try { seen = JSON.parse(localStorage.getItem(KEY) || '{}'); } catch (e) { seen = {}; }

const waited = ms => {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return s + 's';
  if (s < 3600) return Math.floor(s / 60) + 'm ' + (s % 60) + 's';
  return Math.floor(s / 3600) + 'h ' + Math.floor(s % 3600 / 60) + 'm';
};

let perms = [];

function render() {
  const app = document.getElementById('app');
  document.getElementById('count').textContent = perms.length ? perms.length + ' waiting' : '';
  if (!perms.length) { app.innerHTML = '<div class="empty">Nothing is waiting on you.</div>'; return; }
  const now = Date.now();
  app.innerHTML = perms.map(p => {
    const allow = p.options.find(o => o.kind === 'allow_once') || p.options.find(o => o.kind.startsWith('allow'));
    const deny = p.options.find(o => o.kind === 'reject_once') || p.options.find(o => o.kind.startsWith('reject'));
    const line = (verb, o) => o ? `<code class="ans">wheel perm answer ${esc(p.id)} ${verb}</code>` : '';
    return `<div class="req" data-id="${esc(p.id)}">
      <div class="top"><span>from <b>${esc(p.agent)}</b></span><span class="wait" data-id="${esc(p.id)}">seen waiting ${waited(now - seen[p.id])}</span></div>
      <div class="title">${esc(p.title)}</div>
      ${line('allow', allow)}${line('deny', deny)}
    </div>`;
  }).join('');
}

function tick() {
  const now = Date.now();
  document.querySelectorAll('.wait').forEach(el => { el.textContent = 'seen waiting ' + waited(now - seen[el.dataset.id]); });
}

fetch('data/perms.json?t=' + Date.now(), { cache: 'no-store' })
  .then(r => { if (!r.ok) throw new Error(`data/perms.json answered ${r.status}`); return r.json(); })
  .then(j => {
    perms = Array.isArray(j) ? j : [];
    const now = Date.now(), kept = {};
    for (const p of perms) kept[p.id] = seen[p.id] || now;
    seen = kept;
    try { localStorage.setItem(KEY, JSON.stringify(seen)); } catch (e) {}
    render();
    setInterval(tick, 1000);
  })
  .catch(err => { document.getElementById('app').innerHTML = `<div class="err">${esc(err.message)}. Run <code>wheel artifact refresh</code> from the pane.</div>`; });
