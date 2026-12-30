import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// P1 specification only. No production feed or renderer is exercised here.
const scenarios = JSON.parse(readFileSync(new URL('./todo-contract.scenarios.json', import.meta.url), 'utf8'));
const confirmation = ['needs_user', 'needs_review'];

function project({ goal, goalStatus, tasks, nodes, selected }) {
  const visible = tasks.filter(t => t.status !== 'cancelled');
  const first = (...states) => visible.find(t => states.includes(t.status))?.id;
  const review = first(...confirmation);
  const current = first('in_progress') ?? first('blocked', 'waiting');
  const summary = [review, current, first('pending')].filter(Boolean);
  if (summary.length < 3) {
    const completed = new Set(visible.filter(t => t.status === 'completed').map(t => t.id));
    const latest = nodes.filter(n => n.goal === goal && n.status === 'completed'
      && ['task', 'delegation'].includes(n.kind) && n.taskIds.length === 1
      && completed.has(n.taskIds[0]))
      .sort((a, b) => b.at - a.at || b.seq - a.seq)[0];
    if (latest) summary.splice(review ? summary.length : Number(Boolean(current)), 0, latest.taskIds[0]);
  }
  return {
    summary,
    attention: Boolean(review) || confirmation.includes(goalStatus),
    focus: visible.find(t => t.id === selected)?.id ?? summary[0] ?? visible[0]?.id ?? null,
  };
}

assert.ok(scenarios.length);
for (const scenario of scenarios) {
  test(`P1 contract / ${scenario.name}`, () => {
    const ids = scenario.tasks.map(t => t.id);
    assert.equal(new Set(ids).size, ids.length);
    assert.deepEqual(project(scenario), scenario.expected);
  });
}
