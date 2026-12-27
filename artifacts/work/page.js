const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

function panesOf(node, out) {
  if (!node) return out;
  if (node.node === 'pane') out.push(node);
  else { panesOf(node.a, out); panesOf(node.b, out); }
  return out;
}

function row(space, pane) {
  const w = pane.work;
  const name = pane.agent || pane.id;
  const items = w && w.items && w.items.length
    ? w.items.map(i => `<span class="item"><i>${esc(i.kind)}</i>${esc(i.id)}</span>`).join('')
    : '';
  const stage = w && w.stage ? `<span class="stage" style="color:var(--${esc(w.stage)})">${esc(w.stage)}</span>` : '';
  const body = w ? `<div class="items">${items}</div>${stage}${w.note ? `<div class="note">${esc(w.note)}</div>` : ''}`
                 : `<div class="none">nothing declared</div>`;
  return `<div class="row" data-pane="${esc(pane.id)}"><div class="pane">${esc(name)}</div>${body}</div>`;
}

function render(status) {
  let html = '', agents = 0;
  for (const space of status.spaces || []) {
    const panes = panesOf(space.root, []).filter(p => p.kind === 'agent' || p.work);
    if (!panes.length) continue;
    agents += panes.length;
    html += `<h2>${esc(space.name)}</h2>` + panes.map(p => row(space, p)).join('');
  }
  document.getElementById('app').innerHTML = html || '<p class="none">No agent panes.</p>';
  document.getElementById('when').textContent = `${agents} pane${agents === 1 ? '' : 's'} · updated ${new Date().toLocaleTimeString()}`;
}

function load() {
  fetch('data/status.json?t=' + Date.now(), { cache: 'no-store' })
    .then(r => { if (!r.ok) throw new Error(`data/status.json answered ${r.status}`); return r.json(); })
    .then(render)
    .catch(err => { document.getElementById('app').innerHTML = `<p class="err">${esc(err.message)}. Run <code>wheel artifact refresh</code> from the pane.</p>`; });
}
load();
