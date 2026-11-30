const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const { runInNewContext } = require('node:vm');

const html = readFileSync(`${__dirname}/../panel/index.html`, 'utf8');
const app = readFileSync(`${__dirname}/../panel/app.js`, 'utf8');

test('plans match any checked status, with completed hidden by default', async () => {
  const inputs = [...html.matchAll(/<input type="checkbox" value="([^"]+)"([^>]*)>/g)]
    .map(([, value, attrs]) => ({ value, checked: /\bchecked\b/.test(attrs) }));
  assert.deepEqual(inputs.map(input => input.checked), [true, true, false]);

  const plan = (name, statuses) => ({ name, phases: [{ name: 'phase_1', tasks: statuses.map((status, id) => ({ id, status })) }] });
  const plans = [plan('empty', []), plan('todo', ['todo']), plan('running', ['in_progress']),
    plan('failed', ['fail']), plan('partial', ['completed', 'todo']), plan('done', ['completed'])];
  const nodes = new Map();
  const querySelector = selector => {
    if (!nodes.has(selector)) nodes.set(selector, { addEventListener(type, listener) { this[type] = listener; } });
    return nodes.get(selector);
  };
  const window = {
    PpmStandalone: true,
    PpmData: { loadDashboard: async () => ({ projects: [{ id: 'test', plans }] }) },
    PpmMetadata: { formatMetadataTimestamp: () => '' },
    addEventListener() {},
  };
  window.parent = window;
  runInNewContext(app, {
    window, URLSearchParams, location: { search: '' }, setInterval() {},
    document: { querySelector, addEventListener() {}, querySelectorAll: selector =>
      selector === '#plan-filter input:checked' ? inputs.filter(input => input.checked) : [] },
  });
  await new Promise(resolve => setImmediate(resolve));
  const visible = () => [...querySelector('#content').innerHTML.matchAll(/data-key="test\/([^"/]+)"/g)]
    .map(match => match[1]).sort();
  assert.deepEqual(visible(), ['empty', 'failed', 'partial', 'running', 'todo']);
  inputs[0].checked = false;
  inputs[2].checked = true;
  querySelector('#plan-filter').change();
  assert.deepEqual(visible(), ['done', 'failed', 'partial', 'running']);
  inputs.forEach(input => { input.checked = false; });
  querySelector('#plan-filter').change();
  assert.deepEqual(visible(), []);
});
