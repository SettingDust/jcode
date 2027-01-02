import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdirSync, mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

// Set HERDR_TEST_BD to the absolute bd executable path to opt in.
const bd = process.env.HERDR_TEST_BD;
test('real bd persists the task lifecycle and close reason', {skip: !bd}, async t => {
  const source = readFileSync(new URL('./beads.js', import.meta.url), 'utf8');
  const {Beads} = await import('data:text/javascript,' + encodeURIComponent(source));
  const home = mkdtempSync(join(tmpdir(), 'herdr-bd-'));
  t.after(() => rmSync(home, {recursive:true, force:true, maxRetries:10}));
  const root = join(home, 'trial repo');
  mkdirSync(root);
  const env = {...process.env};
  for (const key of Object.keys(env)) {
    if (/^(BEADS_|BD_|DOLT_|GIT_|XDG_)/i.test(key)) delete env[key];
  }
  Object.assign(env, {HOME:home, USERPROFILE:home, APPDATA:home, LOCALAPPDATA:home,
    GIT_TERMINAL_PROMPT:'0', BEADS_NO_UPDATE_CHECK:'1', BEADS_ACTOR:'trial',
    GIT_AUTHOR_NAME:'trial', GIT_AUTHOR_EMAIL:'trial@example.invalid',
    GIT_COMMITTER_NAME:'trial', GIT_COMMITTER_EMAIL:'trial@example.invalid'});
  function run(file, args, timeout = 30000) {
    const result = spawnSync(file, args, {cwd:root, env, timeout, encoding:'utf8', windowsHide:true});
    if (result.error) throw Error(`${args.join(' ')}: ${result.error.message}\n${result.stderr}`);
    return {...result, code:result.status};
  }
  const git = run('git', ['init', '--quiet']);
  assert.equal(git.code, 0, git.stderr);
  const init = run(bd, ['init','-p','trial','--skip-agents','--skip-hooks','--no-adopt','--stealth'], 120000);
  assert.equal(init.code, 0, init.stderr || init.stdout);

  const beads = new Beads(root, (file, args, options) => {
    if (file === 'git') return run(file, args, options.timeout);
    assert.equal(file, 'bd');
    assert.deepEqual(args.slice(0,2), ['-C', root.replaceAll('\\','/')]);
    return run(bd, args, options.timeout);
  });
  const model = beads.model;
  async function act(action, args) {
    await beads.run(action, args);
    assert.equal(model.error, null, `${action}: ${model.error}`);
    assert.equal(model.loading, false);
  }
  await act('refresh');
  assert.equal(model.missing, false);
  assert.deepEqual(model.items, []);
  const title = '验证 CLI 任务';
  await act('create', {title});
  assert.equal(model.items.length, 1);
  const [item] = model.items;
  const {id} = item;
  assert.match(id, /^trial-/);
  assert.equal(item.title, title);
  assert.equal(item.status, 'open');
  await act('start', {id});
  assert.equal(model.items[0].status, 'in_progress');
  await act('show', {id});
  assert.equal(model.detail.id, id);
  assert.equal(model.detail.status, 'in_progress');
  const reason = '已完成 Windows 验证';
  await act('close', {id, reason});
  assert.equal(model.items[0].status, 'closed');
  await act('show', {id});
  assert.equal(model.detail.status, 'closed');
  assert.equal(model.detail.close_reason, reason);
  await act('reopen',{id});
  assert.equal(model.detail.status,'open');
  const text = '--author=测试 & 评论';
  await act('comment',{id,text});
  assert.equal(model.detail.comments.at(-1).text,text);
  const child = run(bd,['create','--title=child','--parent='+id,'--defer=+24h','--json']);
  assert.equal(child.code,0,child.stderr);
  await act('refresh');
  const row = model.items.find(i=>i.title==='child');
  assert.equal(row?.parent,id);
  assert.equal(row.status,'deferred');
  assert.ok(row.dependencies.some(d=>d.type==='parent-child' && d.depends_on_id===id));
  assert.ok(row?.defer_until);
  await act('close',{id:row.id,reason:''});
  assert.equal(model.detail.status,'closed');
});
