const text = value => typeof value === 'string' ? value.trim() : '';
const header = /^(?:Jcode · (session_[\w-]+) · .*? · (\w+)|Worker · (session_[\w-]+) · (\w+)(?: (.*))?)$/;
const event = /^(request|plan|decision|discovery|progress|verification|result) · /;

export function taskMeta(item = {}) {
  const lines = text(item.notes).split(/\r?\n/).map(text).filter(Boolean);
  let session = '', status = item.status, reason = '', result = '', beforeEvents = false;
  const notes = [];
  for (const line of lines) {
    const match = header.exec(line);
    if (match) {
      session = match[1] || match[3];
      status = match[2] || match[4];
      reason = match[5] || '';
      beforeEvents = !!match[1];
      result = '';
      continue;
    }
    if (event.test(line)) beforeEvents = false;
    if (beforeEvents) reason = [reason, line].filter(Boolean).join('\n');
    if (line.startsWith('result · ')) result = line.slice(9);
    notes.push(line.replace(event, ''));
  }
  const needsUser = status === 'needs_user';
  const blocked = needsUser || ['blocked','needs_review','failed'].includes(status);
  const blockedReason = blocked ? reason : '';
  const outcome = item.status === 'closed' || !item.status ? text(item.close_reason) : '';
  const parts = (outcome || result).split(' · ');
  // sync.rs appends the optional HEAD after Delivery::label(). It is only a snapshot.
  const head = /^HEAD at delivery: ([a-f\d]{7,64})$/i.exec(parts.at(-1))?.[1] || '';
  if (head) parts.pop();
  const take = label => parts.length > 1 && parts.at(-1) === label && parts.pop();
  const deployed = take('已部署') ? true : take('尚未部署') || take('已回滚') ? false : null;
  const verified = take('验证通过') ? true : null;
  const committed = take('已提交') ? true : null;
  const name = /^session_([^_]+)/.exec(session)?.[1].toLowerCase() || '';
  return {session, name, blockedReason, needsUser, summary: parts.join(' · '),
    verified, committed, deployed, head, notes: notes.join('\n')};
}
