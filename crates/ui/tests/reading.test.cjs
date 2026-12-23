// SPDX-License-Identifier: MIT

const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { runInNewContext } = require('node:vm');
const { test } = require('node:test');
const assert = require('node:assert/strict');

const script = readFileSync(join(__dirname, '../assets/reading_jump.js'), 'utf8');

async function jump(target, revision = 2) {
  const events = [];
  const block = {
    matches: () => false,
    scrollIntoView: () => events.push('scroll'),
    classList: { add: name => events.push(name) },
    textContent: ' ДАТЫ   проекта ',
  };
  const nodes = {
    'h1,h2,h3,h4,h5,h6': [block],
    '[data-cb-block]': [{ dataset: { cbBlock: 'шаг-1' }, closest: () => block }],
    'a.cb-wikilink': [{ dataset: { slug: 'path/Plan' }, closest: () => block }],
  };
  const view = {
    dataset: { revision: '2' },
    scrollTop: 400,
    querySelector: () => null,
    querySelectorAll: selector => nodes[selector],
  };
  await runInNewContext(`(async () => { ${script} })()`, {
    dioxus: { recv: async () => [revision, target], send: value => events.push(value) },
    document: { getElementById: id => id === 'reading-view' ? view : { value: 'Plan' } },
    requestAnimationFrame: done => done(),
  });
  return { events, top: view.scrollTop };
}

test('headings, block IDs and backlinks scroll to and highlight the matching element', async () => {
  for (const target of [{ Heading: 'Даты проекта' }, { Block: 'шаг-1' }, { Backlink: 'path/Plan' }]) {
    assert.deepEqual((await jump(target)).events, ['scroll', 'cb-link-target', true]);
  }
});

test('missing sections report failure, while title links scroll to the top', async () => {
  assert.deepEqual(await jump({ Heading: 'Missing' }), { events: [false], top: 0 });
  assert.deepEqual(await jump({ Heading: 'Plan' }), { events: [true], top: 0 });
  assert.deepEqual(await jump('Top'), { events: [true], top: 0 });
});

test('late navigation never moves a different note', async () => {
  assert.deepEqual(await jump({ Block: 'шаг-1' }, 1), { events: [], top: 400 });
});
