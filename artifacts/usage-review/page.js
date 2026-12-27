import { nightsOf } from './review.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const evidenceText = e => typeof e === 'string' ? e : JSON.stringify(e, null, 2);

let nights = [];
const failed = {};

function suggestion(s) {
  const mark = (v, label) => `<button class="${v}${s.verdict === v ? ' on' : ''}" data-id="${esc(s.id)}" data-verdict="${v}">${label}</button>`;
  const flagged = s.verdict
    ? `<div class="verdict">Marked <b>${esc(s.verdict)}</b>${s.note ? ': ' + esc(s.note) : ''}</div>` : '';
  return `<div class="sug ${esc(s.verdict || '')}" data-id="${esc(s.id)}">
    <div class="title">${esc(s.title)}</div>
    <div class="evidence">${esc(evidenceText(s.evidence))}</div>
    <div class="row">${mark('good', 'Good')}${mark('bad', 'Bad')}<input data-note="${esc(s.id)}" placeholder="Note (optional)" value="${esc(s.note || '')}"></div>
    ${flagged}${failed[s.id] ? `<div class="fail">${esc(failed[s.id])}</div>` : ''}
  </div>`;
}

function render() {
  const total = nights.reduce((n, night) => n + night.suggestions.length, 0);
  document.getElementById('count').textContent = total ? total + ' suggestions' : '';
  document.getElementById('app').innerHTML = nights.length
    ? nights.map(n => `<h2>${esc(new Date(n.night).toLocaleDateString(undefined, { weekday: 'short', year: 'numeric', month: 'short', day: 'numeric' }))}</h2>${n.suggestions.map(suggestion).join('')}`).join('')
    : '<div class="empty">No review has arrived yet.</div>';
}

document.getElementById('app').addEventListener('click', async e => {
  const b = e.target.closest('button[data-verdict]');
  if (!b) return;
  const id = b.dataset.id, verdict = b.dataset.verdict;
  const input = [...document.querySelectorAll('input[data-note]')].find(i => i.dataset.note === id);
  const note = input ? input.value.trim() : '';
  b.disabled = true;
  try {
    await wheel.flag(id, verdict, note);
    delete failed[id];
    for (const n of nights) for (const s of n.suggestions) if (s.id === id) { s.verdict = verdict; s.note = note; }
  } catch (err) {
    failed[id] = err.message;
  }
  // Redraw only this card: the other cards' typed notes survive.
  const card = b.closest('.sug');
  for (const n of nights) for (const s of n.suggestions) if (s.id === id) {
    const draft = card.querySelector('input').value;
    card.outerHTML = suggestion(s);
    const fresh = [...document.querySelectorAll('.sug')].find(c => c.dataset.id === id);
    fresh.querySelector('input').value = draft;
  }
});

fetch('data/review.json?t=' + Date.now(), { cache: 'no-store' })
  .then(r => { if (!r.ok) throw new Error(`data/review.json answered ${r.status}`); return r.json(); })
  .then(j => {
    if (j.error) throw new Error(j.error);
    nights = nightsOf(j);
    render();
  })
  .catch(err => { document.getElementById('app').innerHTML = `<div class="err">${esc(err.message)}. Run <code>wheel artifact refresh</code> from the pane.</div>`; });
