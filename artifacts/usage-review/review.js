// Turns review.json (what refresh.sh writes) into the page's nights: every night's suggestions from
// the relay's chat companion:wheel-review, newest first, each with the verdict last flagged for it.
//
// A night's message `content` is a JSON object {"suggestions": [{"id", "title", "evidence"}]},
// bare or inside a ```json fence. `id` is the key a flag carries; a suggestion without one is
// keyed "<message id>.<position>". `evidence` is text (counts, timings, the action sequence).
export const CHAT = 'companion:wheel-review';

function body(content) {
  if (typeof content !== 'string') return {};
  const fenced = /```json\s*([\s\S]*?)```/.exec(content);
  try {
    const parsed = JSON.parse(fenced ? fenced[1] : content);
    return parsed && typeof parsed === 'object' ? parsed : {};
  } catch {
    return {};
  }
}

function verdicts(lines) { // suggestion id -> {verdict, note, flagged_ms}, the last flag winning
  const v = {};
  for (const line of lines || []) {
    let flag;
    try { flag = JSON.parse(line); } catch { continue; }
    if (!flag || flag.op !== 'review.flag') continue;
    v[flag.id] = { verdict: flag.verdict ?? null, note: flag.note ?? null, flagged_ms: flag.ts_ms ?? null };
  }
  return v;
}

export function nightsOf(data) {
  const v = verdicts(data.flags);
  const nights = [];
  for (const page of data.pages || []) {
    for (const m of (page && page.messages) || []) {
      if (m.chat_id !== CHAT) continue;
      const list = body(m.content).suggestions;
      const suggestions = [];
      (Array.isArray(list) ? list : []).forEach((s, i) => {
        if (!s || typeof s !== 'object' || Array.isArray(s)) return; // one malformed entry costs only itself
        const id = s.id ?? `${m.id}.${i + 1}`;
        suggestions.push({ ...s, id, ...(v[id] || {}) });
      });
      if (suggestions.length) nights.push({ message: m.id, night: m.created_at, suggestions });
    }
  }
  return nights.sort((a, b) => (a.night < b.night ? 1 : a.night > b.night ? -1 : 0));
}
