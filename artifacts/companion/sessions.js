// Turns sessions.json (what sessions.sh writes) into the page's rows: [{id, project, state}],
// newest first, each id once, at most `max` long. "state" is "working", or "waiting" for a Wheel
// agent pane with an open permission request.

function* objects(v) { // every object in v, v included, depth first
  if (v === null || typeof v !== 'object') return;
  if (!Array.isArray(v)) yield v;
  for (const child of Object.values(v)) yield* objects(child);
}

function panes(status, perms, only) {
  const asking = new Set((perms || []).map((p) => p.agent));
  const rows = [];
  for (const space of (status && status.spaces) || []) {
    for (const node of objects(space.root)) {
      if (node.kind !== 'agent') continue;
      if (only && node.id !== only && node.agent !== only) continue;
      const state = asking.has(node.agent) ? 'waiting' : node.state && node.state.phase === 'busy' ? 'working' : null;
      if (state) rows.push({ id: node.agent, project: space.cwd, state });
    }
  }
  return rows;
}

export function sessionsOf(data, max = 8) {
  const transcripts = (data.transcripts || []).map((t) => ({ id: t.id, project: t.project, state: 'working' }));
  const errors = data.error ? [data.error] : [];
  let rows;
  if (data.source === 'wheel') {
    rows = panes(data.status, data.perms, '');
    if (data.wheel_error) errors.push(data.wheel_error);
  } else if ((data.source || '').startsWith('session:')) {
    rows = panes(data.status, data.perms, data.only);
    if (!rows.length) rows = transcripts;
    // The transcript answers; the pane lookup failing is not news.
    if (data.wheel_error && !rows.length) errors.push(data.wheel_error);
  } else {
    rows = transcripts;
  }
  const seen = new Set();
  const sessions = rows.filter((r) => !seen.has(r.id) && seen.add(r.id)).slice(0, max);
  return { sessions, error: errors.join('; ') };
}
