const local = path => /^(?:[a-z]:[\\/]|\/(?!\/))/i.test(path) && !/[\r\n]/.test(path);
const waiting = '当前项目尚未启用任务管理。';

// Never run bd in Herdr's own cwd.
export function target(spaces, panes, sessionPath) {
  const space = spaces.find(s => s.active);
  if (!space || space.machine) return '';
  const tab = space.tabs?.find(t => t.active);
  const here = tab ? panes.filter(p => p.tab === tab.id) : [];
  const pane = here.find(p => p.focused) ?? here.find(p => p.zoomed) ?? here[0];
  const path = sessionPath || pane?.cwd || space.folder || '';
  return local(path) ? path : '';
}

export class Beads {
  constructor(root, exec) {
    if (!local(root)) root = '';
    this.exec = exec;
    this.model = {root, items:[], loading:false, detail:null, missing:true,
      error:root ? null : '请切换到本机项目。'};
    this.next = 0;
  }
  async repository(path) {
    const result = await this.exec('git', ['-C',path,'rev-parse','--show-toplevel','--path-format=absolute','--git-common-dir'], {timeout:5000});
    if (result.code !== 0) return null;
    const [root,common] = result.stdout.trimEnd().split(/\r?\n/);
    return local(root) && local(common) ? {root,common} : null;
  }
  async project() {
    const repo = await this.repository(this.model.root);
    if (!repo) throw Error('请切换到本机 Git 项目。');
    // Require an existing .beads directory inside this repository. Never let
    // bd discover an unrelated database above a nested checkout.
    const main = repo.common.replace(/\/\.git$/, '');
    const roots = main === repo.common || main === repo.root ? [repo.root] : [main,repo.root];
    for (const root of roots) {
      const owner = await this.repository(root + '/.beads');
      if (owner?.root === root && owner.common === repo.common) return root;
    }
    throw Error(waiting);
  }
  async command(root,args) {
    const result = await this.exec('bd', ['-C', root, '--json', ...args], {timeout:30000});
    if (result.code !== 0) throw Error((result.stderr || result.stdout || 'bd 执行失败').trim().slice(0,280));
    return result.stdout;
  }
  async detail(root,id) {
    const data = JSON.parse(await this.command(root,['show',id,'--include-comments']));
    const item = Array.isArray(data) ? data[0] : data;
    if (item?.id !== id) throw Error('未找到任务');
    return item;
  }
  async run(action, args = {}) {
    const m = this.model;
    if (!m.root || m.loading) return;
    const background = action === 'refresh' && args.background;
    if (background && this.reading) return;
    const request = this.reading = {};
    m.loading = !background;
    m.error = null;
    m.waiting = false;
    let written = false;
    try {
      const id = args.id;
      if (['show','start','close','reopen','comment'].includes(action) &&
          (!id || id.startsWith('-') || !m.items.some(i => i.id === id))) throw Error('请刷新任务列表');
      if (action !== 'refresh' && m.missing) throw Error('请先刷新项目');
      const root = await this.project();
      if (request !== this.reading) return;
      if (action !== 'refresh' && root !== m.project) throw Error('项目已切换，请刷新任务列表。');
      if (action === 'show') {
        m.detail = null;
        m.detail = await this.detail(root,id);
        return;
      }
      if (action !== 'refresh') {
        if (action === 'create' && args.title?.trim())
          await this.command(root,['create','--type=task','--title='+args.title.trim()]);
        else if (action === 'start') await this.command(root,['update',id,'--claim']);
        else if (action === 'close') {
          const reason = args.reason?.trim();
          await this.command(root,reason ? ['close',id,'--reason='+reason] : ['close',id]);
        } else if (action === 'reopen') await this.command(root,['reopen',id]);
        else if (action === 'comment') {
          const text = args.text?.trim();
          if (!text) throw Error('请填写评论');
          await this.command(root,['comments','add',id,'--',text]);
        } else throw Error('请填写任务标题');
        written = true;
        m.detail = null;
      }
      const list = JSON.parse(await this.command(root,['list','--all','--limit=0','--long']));
      if (request !== this.reading) return;
      if (!Array.isArray(list)) throw Error('无法解析 bd 列表');
      if (m.project !== root) m.detail = null;
      m.project = root;
      m.items = list;
      m.missing = false;
      if (written && action !== 'create') m.detail = await this.detail(root,id);
      else if (m.detail && !list.some(i => i.id === m.detail.id && i.updated_at === m.detail.updated_at)) m.detail = null;
    } catch (err) {
      if (request !== this.reading) return;
      const message = String(err.message || err);
      if (!/^请刷新任务列表|^请填写/.test(message)) m.missing = true;
      if (written) m.error = '已写入，请刷新列表，勿重复提交。';
      else if (message === waiting || /no beads (project|database)|not initialized|bd init/i.test(message)) m.error = waiting;
      else if (/^请|^项目已切换/.test(message)) m.error = message;
      else m.error = '任务操作失败，请检查本机 Git 和 bd 后刷新。';
      m.waiting = m.error === waiting;
    } finally {
      if (request === this.reading) {
        this.reading = null;
        m.loading = false;
        this.next = Date.now() + (m.waiting ? 10000 : m.error ? 60000 : 20000);
      }
    }
  }
}
