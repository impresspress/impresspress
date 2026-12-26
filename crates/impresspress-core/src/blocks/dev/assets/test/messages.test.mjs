// The page with a site's messages (`messages.js`, served at
// /b/dev/static/messages.js). Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
//
// What these pin is what a person reads there, and that what a visitor wrote
// is text and nothing else. How it looks, and that the page never scrolls
// sideways, only a browser shows.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = fs.readFileSync(path.join(here, '..', 'messages.js'), 'utf8');

const NONE = 'No messages yet. Send one with the form on the contact page, then come back here.';
const NOT_READ = 'The messages could not be read. Reload this page to try again.';

// As much of an element as the page uses. It has no `innerHTML`: assigning one
// is an error, as is any other property that is not here.
class StubElement {
  constructor(tag) {
    Object.assign(this, { tag, children: [], href: '', className: '', dateTime: '' });
    Object.seal(this);
  }
  append(...children) {
    this.children.push(...children);
  }
  get textContent() {
    return this.children.map((it) => (typeof it === 'string' ? it : it.textContent)).join('');
  }
  set textContent(text) {
    this.children = text === '' ? [] : [String(text)];
  }
  find(tag) {
    return this.children
      .filter((it) => typeof it !== 'string')
      .flatMap((it) => (it.tag === tag ? [it] : []).concat(it.find(tag)));
  }
}

const message = (given = {}) => ({
  id: 'm1',
  name: 'Ann',
  email: 'ann@example.com',
  message: 'Do you bake on Sundays?',
  created_at: '2026-12-24T08:30:00Z',
  ...given,
});

const listed = (messages, total = messages.length) => ({
  ok: true,
  status: 200,
  json: async () => ({ messages, total }),
});

// The page once the script has run and the answer to its question is there.
async function page(answer) {
  const elements = { 'dev-messages-status': new StubElement('p'), 'dev-messages': new StubElement('ul') };
  const asked = [];
  const world = vm.createContext({
    document: {
      getElementById: (id) => elements[id] ?? null,
      createElement: (tag) => new StubElement(tag),
    },
    fetch: async (...request) => {
      asked.push(request);
      return answer();
    },
  });
  const names = Object.getOwnPropertyNames(world);
  vm.runInContext(source, world);
  await new Promise(setImmediate);
  assert.deepEqual(Object.getOwnPropertyNames(world), names, 'nothing is left on the window');
  const status = elements['dev-messages-status'];
  return { said: status.textContent, status, list: elements['dev-messages'], asked };
}

test('a message shows who wrote it, when, and what', async () => {
  const { said, list, asked } = await page(() =>
    listed([message(), message({ name: 'Bo', message: 'One\n\ntwo' })])
  );
  assert.equal(asked.length, 1);
  assert.equal(asked[0][0], '/b/contact/api/messages?limit=100');
  // A message sent since the last look is there after a reload.
  assert.equal(asked[0][1].cache, 'no-store');
  assert.equal(said, '');

  assert.deepEqual(list.children.map((it) => it.tag), ['li', 'li']);
  const [first, second] = list.children;
  // Each is set apart from what is around it, whichever way it is written.
  assert.deepEqual(
    first.find('bdi').map((it) => it.textContent),
    ['Ann', 'ann@example.com', 'Do you bake on Sundays?']
  );
  assert.equal(first.find('a')[0].href, 'mailto:ann@example.com');
  const [time] = first.find('time');
  assert.equal(time.dateTime, '2026-12-24T08:30:00Z');
  // The day and the hour where the reader is.
  assert.equal(
    time.textContent,
    new Date('2026-12-24T08:30:00Z').toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
  );
  assert.equal(second.find('bdi')[2].textContent, 'One\n\ntwo');
});

test('what a visitor wrote is text, whatever it looks like', async () => {
  const tag = '<img src=x onerror=alert(1)>';
  const { list } = await page(() => listed([message({ name: tag, message: tag })]));
  assert.deepEqual(list.find('img'), []);
  assert.deepEqual(
    list.find('bdi').map((it) => it.children),
    [[tag], ['ann@example.com'], [tag]]
  );
});

test('an address leads to a letter to that address and to nothing more', async () => {
  const to = async (email) => (await page(() => listed([message({ email })]))).list.find('a')[0].href;
  assert.equal(await to('a?bcc=x@example.com'), 'mailto:a%3Fbcc%3Dx@example.com');
  assert.equal(await to('a&b%40c@example.com'), 'mailto:a%26b%2540c@example.com');
  assert.equal(await to('a@example.com?subject=x'), 'mailto:a@example.com%3Fsubject%3Dx');
});

test('with no message it says how to get one', async () => {
  const { said, list } = await page(() => listed([]));
  assert.equal(said, NONE);
  assert.deepEqual(list.children, []);
});

test('with more than a hundred it says how many there are', async () => {
  const newest = Array.from({ length: 100 }, (_, index) => message({ id: `m${index}` }));
  const some = await page(() => listed(newest, 250));
  assert.equal(some.said, 'Showing the newest 100 of 250.');
  assert.equal(some.list.children.length, 100);
  assert.equal((await page(() => listed(newest))).said, '');
});

test('when the session has ended there is a way back that needs no password', async () => {
  const { status, list } = await page(() => ({ ok: false, status: 401, json: async () => ({}) }));
  assert.match(status.children[0], /^You were signed out/);
  const [again] = status.find('a');
  assert.equal(again.href, '/b/dev/enter?to=messages');
  assert.deepEqual(list.children, []);
});

test('a list that cannot be read is said to be that, however it fails', async () => {
  for (const answer of [
    // The form's block is switched off.
    () => ({ ok: false, status: 404, json: async () => ({ error: 'NotFound' }) }),
    () => ({ ok: false, status: 500, json: async () => ({}) }),
    () => ({ ok: true, status: 200, json: async () => { throw new SyntaxError('not JSON'); } }),
    () => ({ ok: true, status: 200, json: async () => ({}) }),
    () => { throw new TypeError('Failed to fetch'); },
  ]) {
    const { said, list } = await page(answer);
    assert.equal(said, NOT_READ);
    assert.deepEqual(list.children, []);
  }
});
