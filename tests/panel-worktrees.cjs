const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const { runInNewContext } = require('node:vm');

function mount(cwd, { listStatus = 200, delay, nested = false, phase } = {}) {
  const main = '/repos/acme', linked = '/elsewhere/acme fix', empty = '/repos/acme/worktrees/empty';
  const worktrees = [{ path: main, branch: 'main' }, { path: linked, branch: 'fix/plan' }, { path: empty, branch: null }];
  const files = new Map([
    [main, [{ name: '.ppm', isDir: true }]],
    [main + '/.ppm', [{ name: 'main-plan', isDir: true }]],
    [linked + '/.ppm', [{ name: 'linked-plan', isDir: true }]],
  ]);
  const tasksDir = main + '/.ppm/main-plan/tasks';
  const phasePath = tasksDir + '/phase_0.json';
  if (phase) files.set(tasksDir, [{ name: 'phase_0.json', isDir: false }]);
  if (nested) {
    files.set(main + '/sub', [{ name: '.ppm', isDir: true }]);
    files.set(main + '/sub/.ppm', [{ name: 'nested-plan', isDir: true }]);
  }
  const nodes = new Map(), reads = [], messages = [];
  const node = selector => {
    if (!nodes.has(selector)) nodes.set(selector, { addEventListener(type, listener) { this[type] = listener; } });
    return nodes.get(selector);
  };
  const window = {
    parent: { postMessage: message => messages.push(message) },
    addEventListener(type, listener) { this[type] = listener; },
  };
  let poll;
  const context = {
    window, URLSearchParams, location: { search: '?' + new URLSearchParams({ cwd }) },
    setInterval(fn) { poll = fn; }, setTimeout() {},
    document: {
      querySelector: node, addEventListener() {},
      querySelectorAll: selector => selector === '#plan-filter input:checked' ? [{ value: 'not_started' }] : [],
    },
    async fetch(url) {
      const target = new URL(url, 'http://pi-web.test');
      const response = (status, body) => ({ ok: status === 200, status, json: async () => body });
      if (target.pathname === '/api/worktrees') {
        const requested = target.searchParams.get('cwd');
        const current = worktrees.find(tree => tree.path === requested);
        return response(listStatus, {
          currentWorktreePath: current?.path ?? null,
          worktrees: requested.startsWith('/unrelated') ? [{ path: '/unrelated', branch: 'main' }] : worktrees,
        });
      }
      const path = decodeURIComponent(target.pathname.replace('/api/files', ''));
      reads.push(path);
      if (delay) await delay(path);
      if (phase && path === phasePath) return response(200, { content: JSON.stringify(phase) });
      const entries = files.get(path);
      return entries ? response(200, { entries }) : response(404, {});
    },
  };
  for (const script of ['metadata.js', 'ppm-data.js', 'app.js']) {
    runInNewContext(readFileSync(`${__dirname}/../panel/${script}`, 'utf8'), context);
  }
  return {
    main, linked, empty, reads, messages, node, poll,
    select: value => node('#project').change({ target: { value } }),
    switchChat: cwd => window.message({ data: { type: 'pi-web:context', cwd } }),
    listStatus: status => { listStatus = status; },
    content: () => node('#content').innerHTML,
  };
}

const settled = () => new Promise(resolve => setImmediate(resolve));

test('panel lint allows empty or omitted steps but still warns on missing goal and verify', async () => {
  const complete = { goal: 'Fix lint', contract: 'Steps are optional.', verify: 'Run panel tests.' };
  const task = (id, details) => ({ id, title: id, status: 'todo', agent: 'implement', files: [id + '.js'], details });
  const panel = mount('/repos/acme', { phase: { phase: 'phase_0', tasks: [
    task('EMPTY', { ...complete, steps: [] }),
    task('OMITTED', complete),
    task('MISSING', { contract: complete.contract }),
  ] } });
  await settled();
  const html = panel.content();
  assert.doesNotMatch(html, /(?:EMPTY|OMITTED): details missing context-packet fields/);
  assert.match(html, /MISSING: details missing context-packet fields: goal, verify</);
});

test('shows same-repo worktrees and switches plans without switching chat', async () => {
  const panel = mount('/repos/acme');
  await settled();
  const project = panel.node('#project');
  assert.equal(project.value, panel.main);
  assert.match(project.innerHTML, /fix\/plan — \/elsewhere\/acme fix/);
  assert.match(project.innerHTML, /\/repos\/acme\/worktrees\/empty/);
  assert.match(panel.content(), /main-plan/);
  assert.ok(!panel.reads.some(path => path.startsWith(panel.linked)));

  panel.select(panel.linked);
  await settled();
  assert.match(panel.content(), /linked-plan/);
  assert.doesNotMatch(panel.content(), /main-plan/);
  panel.poll();
  await settled();
  assert.equal(project.value, panel.linked);
  assert.match(panel.content(), /linked-plan/);
  assert.match(panel.content(), /project[^<]*\/elsewhere\/acme fix/);
  assert.deepEqual(panel.messages.map(message => message.type), ['pi-web:ready']);

  panel.select(panel.empty);
  await settled();
  assert.equal(project.value, panel.empty);
  assert.match(panel.content(), /No plans found/);
  assert.doesNotMatch(panel.content(), /main-plan/);
});

test('defaults to the linked checkout for a session in its subdirectory', async () => {
  const panel = mount('/elsewhere/acme fix/src');
  await settled();
  assert.equal(panel.node('#project').value, panel.linked);
  assert.match(panel.content(), /linked-plan/);
});

test('keeps workspace plans when Pi Web cannot list worktrees', async () => {
  const panel = mount('/repos/acme', { listStatus: 404 });
  await settled();
  assert.match(panel.content(), /main-plan/);
  assert.doesNotMatch(panel.node('#project').innerHTML, /\/elsewhere/);
});

test('preserves a nested PPM workspace and lists checkout roots alongside it', async () => {
  const panel = mount('/repos/acme/sub', { nested: true });
  await settled();
  assert.equal(panel.node('#project').value, panel.main + '/sub');
  assert.match(panel.content(), /nested-plan/);
  panel.select(panel.linked);
  await settled();
  assert.match(panel.content(), /linked-plan/);
});

test('keeps explicit selection across a temporary API failure and same-repo chat change', async () => {
  const panel = mount('/repos/acme');
  await settled();
  panel.select(panel.linked);
  await settled();
  panel.listStatus(503);
  panel.poll();
  await settled();
  assert.equal(panel.node('#project').value, panel.linked);
  assert.match(panel.content(), /linked-plan/);
  panel.listStatus(200);
  panel.switchChat('/repos/acme/src');
  await settled();
  assert.equal(panel.node('#project').value, panel.linked);
  panel.switchChat('/unrelated');
  await settled();
  assert.equal(panel.node('#project').value, '/unrelated');
  assert.doesNotMatch(panel.node('#project').innerHTML, /acme/);
});

test('an old poll cannot replace a newly selected worktree', async () => {
  let release;
  let hold = false;
  const panel = mount('/repos/acme', { delay: path => {
    if (hold && path === '/repos/acme/.ppm') return new Promise(resolve => { release = resolve; });
  } });
  await settled();
  hold = true;
  panel.poll();
  await settled();
  assert.equal(typeof release, 'function');
  panel.select(panel.linked);
  await settled();
  assert.match(panel.content(), /linked-plan/);
  release();
  await settled();
  assert.equal(panel.node('#project').value, panel.linked);
  assert.match(panel.content(), /linked-plan/);
  assert.doesNotMatch(panel.content(), /main-plan/);
});
