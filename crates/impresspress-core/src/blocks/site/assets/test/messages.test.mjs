// The messages of the contact form (`messages.js`): what a stranger wrote is
// text, a letter to them is a letter to them alone, and nobody's message is
// left out or shown twice.
import test from 'node:test';
import assert from 'node:assert/strict';
import { letterTo, messagesFrom, resized, showMessages, whenSent } from './load.mjs';

const HOST = 'bakery.example';
const HOSTILE = '<img src=x onerror=alert(1)>';

/** An element that takes children and properties, and no markup. */
class Element {
  children = [];
  attributes = new Map();
  classList = { toggle: (name, isOn) => (this[name] = isOn) };
  constructor(tag) {
    this.tag = tag;
  }
  append(...children) {
    this.children.push(...children);
  }
  set innerHTML(_) {
    throw new Error('markup');
  }
  addEventListener(_type, listener) {
    this.press = listener;
  }
  focus() {
    this.isFocused = true;
  }
  setAttribute(name, value) {
    this.attributes.set(name, value);
  }
  removeAttribute(name) {
    this.attributes.delete(name);
    if (name === 'tabindex') delete this.tabIndex;
  }
  remove() {
    this.isGone = true;
  }
  /** All of its text, as it was given. */
  get text() {
    return this.children.map((it) => (typeof it === 'string' ? it : it.text)).join('|');
  }
  all(tag) {
    const elements = this.children.filter((it) => it instanceof Element);
    const inside = elements.flatMap((it) => it.all(tag));
    return [...elements.filter((it) => it.tag === tag), ...inside];
  }
}

const message = (id, more = {}) => ({
  id: String(id),
  name: `name ${id}`,
  email: 'ann@example.test',
  message: `text ${id}`,
  created_at: '2026-05-01T09:30:00.123456789+00:00',
  ...more,
});

/** Messages `from` down to `to`: a higher number is a newer one. */
const down = (from, to) => Array.from({ length: from - to + 1 }, (_, n) => message(from - n));

/** The list in a page, over a site that has `site.messages`. */
function list(messages) {
  const site = { messages, asked: [], refused: [], said: '' };
  const parts = new Map();
  const find = (selector) => {
    if (!parts.has(selector)) parts.set(selector, new Element(selector));
    return parts.get(selector);
  };
  const answer = (limit, offset) => ({
    messages: site.messages.slice(offset, offset + limit),
    total: site.messages.length,
  });
  showMessages({
    document: { createElement: (tag) => new Element(tag) },
    host: HOST,
    find,
    async ask(_method, name) {
      site.asked.push(name);
      if (site.status !== undefined) return { status: site.status, says: {} };
      return { status: 200, says: answer(...name.match(/\d+/g).map(Number)) };
    },
    say: (text) => (site.said = text),
    refused: (status) => site.refused.push(status),
    first: answer(50, 0),
  });
  const items = () => find('[data-messages]').children;
  return {
    site,
    items,
    older: find('[data-older]'),
    count: () => find('[data-count]').textContent,
    texts: () => items().map((it) => it.all('p').at(-1).text),
  };
}

const range = (from, to) => down(from, to).map((it) => it.message);

test('what a visitor wrote is shown as text', () => {
  const hostile = message(1, { name: HOSTILE, email: HOSTILE, message: `${HOSTILE}\n${HOSTILE}` });
  const { items } = list([hostile]);
  const [item] = items();
  const written = item.all('bdi').map((it) => it.children);
  assert.deepEqual(written, [[HOSTILE], [HOSTILE], [`${HOSTILE}\n${HOSTILE}`]]);
  assert.deepEqual(item.all('img'), []);
  assert.deepEqual(item.all('a'), [], 'that is no address to write to');
});

test('a letter goes to one address, about this site, and holds nothing more', () => {
  assert.equal(
    letterTo('ann@example.test', HOST),
    'mailto:ann@example.test?subject=Your%20message%20to%20bakery.example',
  );
  for (const address of [
    'a?bcc=eve@example.test',
    'a&cc=eve@example.test',
    'a%0d%0aBcc:eve@example.test'.replace(':', '%3a'),
    'a%2Ceve%40evil.test@example.test',
    'a#b@example.test',
    'ann@example.test?bcc=eve%40evil.test&body=hello',
    "o'brien+shop@example.test",
    'jürgen@bäckerei.example',
  ]) {
    const [to, headers, ...more] = letterTo(address, HOST).slice('mailto:'.length).split('?');
    assert.equal(decodeURIComponent(to), address);
    assert.equal(to.split('@').length, 2, to);
    assert.doesNotMatch(to, /[?&#,;:\s]/);
    assert.equal(headers, 'subject=Your%20message%20to%20bakery.example');
    assert.deepEqual(more, []);
  }
});

test('an address that a mail program may read as two is no link', () => {
  for (const address of [
    'ann@example.test,eve@evil.test',
    'ann,eve@evil.test',
    'ann;eve@evil.test',
    '"ann"<eve@evil.test',
    'ann(comment)@evil.test',
    'bcc:eve@evil.test',
    'ann@example.test\r\nBcc:eve@evil.test',
    'ann\nbcc@evil.test',
    'ann\u202e@evil.test',
    'ann\u200b@evil.test',
    'ann\ud800@evil.test',
    'ann',
    '',
  ]) {
    assert.equal(letterTo(address, HOST), null, JSON.stringify(address));
  }
});

test('an empty list says so', () => {
  const { count, older, items } = list([]);
  assert.match(count(), /^No messages yet\./);
  assert.equal(older.isGone, true);
  assert.deepEqual(items(), []);
});

test('the older messages come when they are asked for', async () => {
  const { site, count, older, items, texts } = list(down(51, 1));
  assert.equal(count(), '51 messages, the newest first.');
  assert.deepEqual(texts(), range(51, 2));
  assert.equal(older.isGone, undefined);
  await older.press();
  assert.deepEqual(site.asked, [messagesFrom(49, 51)]);
  assert.deepEqual(texts(), range(51, 1));
  assert.equal(items()[50].isFocused, true, 'the first of the older ones');
  assert.equal(older.isGone, true);
  assert.equal(site.said, '');

  assert.equal(list(down(50, 1)).older.isGone, true, 'there are none');
});

test('pressing twice brings the older messages once', async () => {
  const { site, older, texts } = list(down(120, 1));
  // As a browser does it: a disabled button takes no press.
  const press = () => (older.disabled ? undefined : older.press());
  await Promise.all([press(), press()]);
  assert.equal(site.asked.length, 1);
  assert.deepEqual(texts(), range(120, 21));
  await press();
  assert.deepEqual(texts(), range(120, 1), 'and then the button works');
});

test('a message higher than its box says so, and the keyboard reaches it', () => {
  const [item] = list(down(1, 1)).items();
  const [hint, text] = item.all('p').slice(-2);
  const measure = (offsetHeight, scrollHeight, clientHeight) => {
    Object.assign(text, { offsetHeight, scrollHeight, clientHeight });
    resized.get(text)();
    return [hint.hidden, text.long, text.tabIndex, text.attributes.get('aria-label')];
  };
  assert.equal(hint.hidden, true);
  assert.deepEqual(measure(300, 900, 298), [false, true, 0, 'The whole message']);
  assert.match(hint.text, /Scroll inside its box/);
  const short = [true, false, undefined, undefined];
  assert.deepEqual(measure(300, 300, 300), short);
  assert.deepEqual(measure(24, 31, 24), short, 'its letters reach out of the line');
});

test('messages that come in meanwhile hide none and show none twice', async () => {
  for (const [meanwhile, asked] of [
    [1, 1],
    [50, 2],
    [120, 3],
  ]) {
    const { site, count, older, texts } = list(down(120, 1));
    site.messages = down(120 + meanwhile, 1);
    await older.press();
    assert.equal(site.asked.length, asked);
    assert.match(site.said, /New messages came in/);
    assert.equal(count(), `${120 + meanwhile} messages, the newest first.`);
    while (!older.isGone) await older.press();
    assert.deepEqual(texts(), range(120, 1));
  }
});

test('a list that has lost the last message here says that it has changed', async () => {
  const { site, older, texts } = list(down(60, 1));
  site.messages = site.messages.filter((it) => it.id !== '11');
  await older.press();
  assert.match(site.said, /has changed/);
  assert.deepEqual(texts(), range(60, 11));
  assert.equal(older.disabled, false);
});

test('without an answer the list stays, and the button works again', async () => {
  const { site, older, texts } = list(down(51, 1));
  site.status = 500;
  await older.press();
  assert.deepEqual(site.refused, [500]);
  assert.deepEqual(texts(), range(51, 2));
  assert.equal(older.disabled, false);
  site.status = 0;
  await older.press();
  assert.deepEqual(site.refused, [500, 0]);
  site.status = undefined;
  await older.press();
  assert.deepEqual(texts(), range(51, 1));
});

test('the time is the readers own, with the year', () => {
  const time = '2026-12-31T23:30:00.123456789+00:00';
  const zone = process.env.TZ;
  try {
    process.env.TZ = 'Pacific/Auckland';
    assert.match(whenSent(time), /2027/);
    process.env.TZ = 'America/New_York';
    assert.match(whenSent(time), /2026/);
  } finally {
    if (zone === undefined) delete process.env.TZ;
    else process.env.TZ = zone;
  }
});
