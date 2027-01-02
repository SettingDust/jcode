import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync,mkdirSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {spawnSync} from 'node:child_process';
import {join} from 'node:path';
const repo={code:0,stdout:'/repo\n/repo/.git\n'};
const {Beads,target}=await import('data:text/javascript,'+encodeURIComponent(readFileSync(new URL('./beads.js',import.meta.url),'utf8')));
const ok=value=>({code:0,stdout:JSON.stringify(value)});

test('target follows focused local pane, never assumes a remote path is local',()=>{
  const space={active:true,folder:'/repo',tabs:[{id:2,active:true}]};
  const panes=[{tab:2,cwd:'/first'},{tab:2,cwd:'E:/work here',focused:true}];
  assert.equal(target([space],panes),'E:/work here');
  assert.equal(target([{...space,machine:'elsewhere'}],panes),'');
  assert.equal(target([space],[]),'/repo');
  assert.equal(target([space],panes,'E:/restored'),'E:/restored');
  assert.equal(target([{...space,machine:'remote'}],panes,'E:/restored'),'');
  assert.equal(target([],panes),'');
});

test('late background reads cannot replace a successful write',async()=>{
  let release;
  const commands=[];
  const board=new Beads('/repo',async(file,args)=>{
    if(file==='git') return repo;
    commands.push(args);
    if(commands.length===1) return new Promise(resolve=>{release=resolve;});
    return ok([{id:'p-1',title:'one'}]);
  });
  board.model.missing=false;board.model.project='/repo';
  const read=board.run('refresh',{background:true});
  await new Promise(resolve=>setImmediate(resolve));
  await board.run('create',{title:'--example & 测试'});
  release(ok([]));await read;
  assert.deepEqual(commands[1],['-C','/repo','--json','create','--type=task','--title=--example & 测试']);
  assert.equal(board.model.items[0].id,'p-1');
});

test('reject stale ids, preserve last rows and block repeat writes after a failed readback',async()=>{
  let count=0;
  const board=new Beads('/repo',async file=> file==='git' ? repo : ++count===1 ? ok([]) : {code:1,stderr:'offline'});
  const m=board.model;
  m.missing=false;m.project='/repo';m.items=[{id:'p-1',status:'open'}];
  await board.run('start',{id:'other'});assert.equal(count,0);
  await board.run('close',{id:'p-1',reason:'done'});
  assert.match(m.error,/已写入/);assert.equal(m.missing,true);
  assert.equal(m.items[0].status,'open');
  await board.run('close',{id:'p-1',reason:'done'});assert.equal(count,2);
});

test('resolve main worktree on refresh and refuse outer database after nested init',async t=>{
  const dir=mkdtempSync(join(tmpdir(),'panel git '));
  t.after(()=>rmSync(dir,{recursive:true,force:true,maxRetries:5}));
  const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!/^GIT_/i.test(k)));
  const git=args=>{
    const r=spawnSync('git',args,{cwd:dir,encoding:'utf8',env});
    return {...r,code:r.status};
  };
  const calls=[];
  const exec=(file,args)=>{
    if(file==='git') return git(args);
    calls.push([file,...args]);return ok([{id:'main-1'}]);
  };
  const plain=new Beads(dir,exec);
  await plain.run('refresh');assert.match(plain.model.error,/本机 Git/);
  await plain.run('create',{title:'blocked'});
  for(const args of [['init','main'],['-C','main','-c','user.name=Test','-c','user.email=t@example.invalid','commit','--allow-empty','-m','first'],['-C','main','worktree','add','../linked']]){
    const r=git(args);assert.equal(r.code,0,r.stderr);
  }
  const sub=join(dir,'linked','sub');mkdirSync(sub);
  const board=new Beads(sub,exec);
  await board.run('refresh');assert.equal(board.model.waiting,true);
  assert.deepEqual(calls,[]);
  mkdirSync(join(dir,'main','.beads'));
  await board.run('refresh');
  const main=git(['-C','main','rev-parse','--show-toplevel']).stdout.trim();
  assert.equal(board.model.project,main);assert.equal(board.model.root,sub);
  assert.deepEqual(calls,[['bd','-C',main,'--json','list','--all','--limit=0','--long']]);
  assert.equal(git(['init',sub]).code,0);
  await board.run('start',{id:'main-1'});
  assert.equal(board.model.waiting,true);assert.equal(calls.length,1);
});

test('validate mutations and read back comments',async()=>{
  const calls=[], id='p-1', text='--author=literal';
  const board=new Beads('/repo',(file,args)=>{
    if(file==='git') return repo;
    calls.push(args.slice(3));
    return ok([{id,comments:[{text}]}]);
  });
  await board.run('refresh');
  for(const action of ['reopen','comment']) await board.run(action,{id:'missing',text});
  await board.run('comment',{id,text:'  '});
  assert.match(board.model.error,/请填写评论/);
  assert.equal(calls.length,1);
  for(const [action,args,expected] of [
    ['close',{reason:''},['close',id]],
    ['close',{reason:' done '},['close',id,'--reason=done']],
    ['reopen',{},['reopen',id]],
    ['comment',{text},['comments','add',id,'--',text]],
  ]) {
    await board.run(action,{id,...args});
    assert.deepEqual(calls.at(-3),expected);
    assert.deepEqual(calls.at(-1),['show',id,'--include-comments']);
    assert.equal(board.model.detail.comments[0].text,text);
  }
});

test('hide CLI errors and reject network paths',async()=>{
  for(const path of ['//server/share','\\\\server\\share']) assert.equal(target([{active:true,folder:path}],[]),'');
  for(const stderr of ['No beads database found. Run bd init','offline']) {
    const board=new Beads('/repo',file=>file==='git'?repo:{code:1,stderr});
    await board.run('refresh');assert.equal(board.model.waiting,stderr!=='offline');
    assert.doesNotMatch(board.model.error,/database|offline|bd init/);
  }
});
