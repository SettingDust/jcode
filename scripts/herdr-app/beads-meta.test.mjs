import {test} from 'node:test';
import assert from 'node:assert/strict';
import {taskMeta} from './beads-meta.js';

const session = 'session_Ant_1798873540084_afc6718f63997ae8';
const head = '380c340bc9fce9aa36179909f2201d32a6c957ee';
test('closed result uses the Rust delivery suffix', () => {
  const close_reason = `完成 · 本机 · 已提交 · 验证通过 · 已部署 · HEAD at delivery: ${head}`;
  assert.deepEqual(taskMeta({status:'closed', close_reason, notes:`Jcode · ${session} · master · completed\nprogress · 备注`}),
    {session,name:'ant',summary:'完成 · 本机',needsUser:false,blockedReason:'',notes:'备注',verified:true,committed:true,deployed:true,head});
});
test('HEAD and verification prose do not confirm delivery', () => {
  for (const label of ['尚未部署','已回滚']) {
    const m = taskMeta({notes:`verification · 验证通过\nresult · 未验证通过 · ${label} · HEAD at delivery: ${head}`});
    assert.deepEqual([m.verified,m.committed,m.deployed,m.head],[null,null,false,head]);
  }
  assert.equal(taskMeta({notes:'验证通过'}).verified,null);
});
test('latest sync supersedes older outcomes and reasons', () => {
  const notes = `Jcode · ${session} · main · completed\nresult · old · 已部署\nJcode · ${session} ·  · needs_user\n授权 等待登录\nprogress · 进行中`;
  const m = taskMeta({notes,status:'blocked'});
  assert.equal(m.blockedReason,'授权 等待登录');
  assert.equal(m.needsUser,true);
  assert.equal(m.deployed,null);
  const worker = taskMeta({notes:`Worker · ${session} · pending \nWorker · ${session} · needs_user 登录`});
  assert.equal(worker.session,session);
  assert.equal(worker.blockedReason,'登录');
  assert.equal(worker.notes,'');
});
