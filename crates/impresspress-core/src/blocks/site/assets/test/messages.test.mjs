// The messages of the contact form (`messages.js`): what a stranger wrote is
// text, a letter to them is a letter to them alone, nobody's message is left
// out or shown twice, and one that is deleted was asked about first.
import test from 'node:test';
import assert from 'node:assert/strict';
import { dateOf, letterTo, messagesBefore, resized, showMessages } from './load.mjs';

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
    for (const it of children) if (it instanceof Element) it.parent = this;
    this.children.push(...children);
  }
  prepend(child) {
    child.parent = this;
    this.children.unshift(child);
  }
  get #place() {
    return this.parent.children.indexOf(this);
  }
  get nextElementSibling() {
    return this.parent.children[this.#place + 1] ?? null;
  }
  get previousElementSibling() {
    return this.parent.children[this.#place - 1] ?? null;
  }
  replaceWith(other) {
    other.parent = this.parent;
    this.parent.children[this.#place] = other;
  }
  set innerHTML(_) {
    throw new Error('markup');
  }
  addEventListener(_type, listener) {
    this.press = listener;
  }
  focus(options) {
    this.isFocused = true;
    this.focusedWith = options;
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
    this.parent?.children.splice(this.#place, 1);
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

/** A higher number is sent later. Ten at a time are sent at the same moment. */
const sentAt = (id) =>
  new Date(Date.UTC(2026, 4, 1) + Math.floor(id / 10) * 1000).toISOString().replace('Z', '+00:00');

const message = (id, more = {}) => ({
  id: String(id),
  name: `name ${id}`,
  email: 'ann@example.test',
  message: `text ${id}`,
  created_at: sentAt(id),
  seen_at: '',
  ...more,
});

/** Messages `from` down to `to`: a higher number is a newer one. */
const down = (from, to) => Array.from({ length: from - to + 1 }, (_, n) => message(from - n));

const LISTED_AT = '2026-05-02T09:30:00.5+00:00';

/** The list in a page, over a site that has `site.messages`. */
function list(messages, since = LISTED_AT) {
  const site = {
    messages,
    asked: [],
    refused: [],
    said: '',
    isSignedOut: false,
    changes: [],
  };
  const parts = new Map();
  const find = (selector) => {
    if (!parts.has(selector)) parts.set(selector, new Element(selector));
    return parts.get(selector);
  };
  const answer = (name) => {
    const query = new URLSearchParams(name.split('?')[1]);
    const [time, id] = [query.get('before'), Number(query.get('before_id'))];
    const isBefore = (it) =>
      !time || it.created_at < time || (it.created_at === time && Number(it.id) < id);
    return {
      messages: site.messages.filter(isBefore).slice(0, Number(query.get('limit'))),
      total: site.messages.length,
    };
  };
  showMessages({
    document: { createElement: (tag) => new Element(tag) },
    host: HOST,
    find,
    async ask(method, name, body) {
      site.asked.push(body ? [method, name, body] : [method, name]);
      if (site.status !== undefined) return { status: site.status, says: {} };
      if (method === 'GET') return { status: 200, says: answer(name) };
      if (method === 'DELETE') {
        const before = site.messages.length;
        site.messages = site.messages.filter((it) => `messages/${it.id}` !== name);
        const total = site.messages.length;
        return { status: 200, says: { deleted: total < before, total } };
      }
      return { status: 204, says: {} };
    },
    async change(send, slow) {
      assert.match(slow, /unusually long/);
      site.changes.push(await send());
    },
    marks: (sent) => (site.marking = sent),
    say: (text) => (site.said = text),
    explain: (text) => (site.said = text),
    refused: (status) => site.refused.push(status),
    signedOut: () => (site.isSignedOut = true),
    since,
    first: answer(messagesBefore()),
  });
  const items = () => find('[data-messages]').children;
  /** The button `label` of an item, as a browser has it: none that is not there. */
  const button = (item, label) => item.all('button').find((it) => it.text === label);
  return {
    site,
    items,
    find,
    button,
    older: find('[data-older]'),
    count: () => find('[data-count]').textContent,
    texts: () => items().map((it) => it.all('p').find((p) => p.className === 'wrote').text),
    names: () => items().map((it) => it.all('h2')[0].text),
    /** Press Delete at `item`, and yes. */
    async remove(item) {
      button(item, 'Delete').press();
      await button(item, 'Delete the message').press();
    },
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
  assert.match(count(), /^There are no messages\. When somebody sends one /);
  assert.equal(older.isGone, true);
  assert.deepEqual(items(), []);
});

test('the older messages come when they are asked for', async () => {
  const { site, count, older, items, texts } = list(down(51, 1));
  assert.equal(count(), '51 messages, the newest first.');
  assert.deepEqual(texts(), range(51, 2));
  assert.equal(older.isGone, undefined);
  await older.press();
  const [first] = down(2, 2);
  assert.deepEqual(site.asked, [['GET', messagesBefore(first)]]);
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
  const text = item.all('p').find((it) => it.className === 'wrote');
  const hint = item.all('p').find((it) => it.className === 'small');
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
  for (const meanwhile of [1, 50, 120]) {
    const { site, count, older, texts } = list(down(120, 1));
    site.messages = down(120 + meanwhile, 1);
    await older.press();
    assert.equal(site.asked.length, 1);
    assert.match(site.said, /New messages came in/);
    assert.equal(count(), `${120 + meanwhile} messages, the newest first.`);
    while (!older.isGone) await older.press();
    assert.deepEqual(texts(), range(120, 1));
  }
});

test('messages deleted elsewhere take none of the others along', async () => {
  const { site, count, older, texts } = list(down(120, 1));
  // Some that are here, the last one here among them, and one that would come next.
  const gone = ['119', '90', '71', '70'];
  site.messages = site.messages.filter((it) => !gone.includes(it.id));
  await older.press();
  assert.equal(count(), '116 messages, the newest first.');
  assert.equal(site.said, '');
  await older.press();
  const rest = range(69, 1);
  assert.deepEqual(texts(), [...range(120, 71), ...rest]);
  assert.equal(older.isGone, true);
});

test('older messages that are gone meanwhile are said to be', async () => {
  const { site, older, find } = list(down(51, 1));
  site.messages = site.messages.slice(0, 50);
  await older.press();
  assert.match(site.said, /no older messages/);
  assert.equal(older.isGone, true);
  assert.equal(find('h1').isFocused, true, 'the button had the focus');
});

test('a message is deleted after a question that says whose it is', async () => {
  const { site, items, button, count, names, remove } = list(down(3, 1));
  const [, item] = items();
  assert.equal(button(item, 'Delete the message'), undefined);
  assert.match(
    button(item, 'Delete').attributes.get('aria-label'),
    /^Delete the message from .name 2.$/,
  );
  button(item, 'Delete').press();
  assert.equal(button(item, 'Delete'), undefined, 'the question takes its place');
  const question = item.all('div')[0];
  assert.equal(question.isFocused, true);
  // The page stays where the finger is.
  assert.deepEqual(question.focusedWith, { preventScroll: true });
  assert.match(
    question.text,
    /^Delete the message from \u2068name 2\u2069\? This cannot be undone\./,
  );
  assert.match(question.text, /zip/);
  assert.equal(question.attributes.get('aria-labelledby'), question.all('p')[0].id);
  button(item, 'Keep the message').press();
  assert.equal(button(item, 'Delete').isFocused, true);
  assert.deepEqual(site.asked, []);

  await remove(item);
  assert.deepEqual(site.asked, [['DELETE', 'messages/2']]);
  assert.deepEqual(names(), ['name 3', 'name 1']);
  assert.equal(count(), '2 messages, the newest first.');
  assert.equal(site.said, 'Deleted: the message from \u2068name 2\u2069.');
});

test('after a deletion one is at the next message, or the one before, or the heading', async () => {
  const { items, find, count, older, remove } = list(down(3, 1));
  const [a, b, c] = items();
  await remove(b);
  assert.equal(c.isFocused, true);
  await remove(c);
  assert.equal(a.isFocused, true);
  assert.equal(find('h1').isFocused, undefined);
  await remove(a);
  assert.equal(find('h1').isFocused, true);
  assert.match(count(), /^There are no messages\. When somebody sends one /);
  assert.equal(older.isGone, true);
});

test('the list goes on where it was after a deletion, also of all that are here', async () => {
  const some = list(down(120, 1));
  await some.remove(some.items()[49]);
  await some.remove(some.items()[3]);
  await some.older.press();
  assert.deepEqual(
    some.texts(),
    range(120, 21).filter((it) => !['text 71', 'text 117'].includes(it)),
  );
  assert.equal(some.site.said, '');

  const all = list(down(60, 1));
  while (all.items().length > 0) await all.remove(all.items()[0]);
  assert.equal(all.count(), '10 more messages.');
  assert.equal(all.older.isGone, undefined);
  await all.older.press();
  assert.deepEqual(all.texts(), range(10, 1));
  assert.equal(all.count(), '10 messages, the newest first.');
  assert.equal(all.site.said, '');

  const but = list(down(51, 1));
  while (but.items().length > 0) await but.remove(but.items()[0]);
  assert.equal(but.count(), '1 more message.');
});

test('how many there are is what the site says after a deletion', async () => {
  // Deleted in another tab, which this one does not know, or knows already.
  for (const isKnown of [false, true]) {
    const { site, items, older, count, remove } = list(down(120, 1));
    site.messages = site.messages.filter((it) => it.id !== '118');
    if (isKnown) await older.press();
    await remove(items()[2]);
    assert.equal(count(), '119 messages, the newest first.');
    assert.equal(site.said, 'Deleted: the message from \u2068name 118\u2069.');
    await older.press();
    assert.equal(count(), '119 messages, the newest first.');
    assert.equal(site.said, '', 'none came in');
  }
  // One that did come in is said to be, also when another was deleted.
  const { site, items, count, remove } = list(down(3, 1));
  site.messages = down(4, 1);
  await remove(items()[0]);
  assert.equal(count(), '3 messages, the newest first.');
  assert.match(site.said, /^Deleted: .*\. New messages came in\. /);
});

test('a deletion without an answer can be asked for again, and says so', async () => {
  const { site, items, button, texts } = list(down(2, 1));
  const [item] = items();
  button(item, 'Delete').press();
  const question = item.all('div')[0];
  const yes = button(item, 'Delete the message');
  for (const [status, why, outcome] of [
    [0, /may already be deleted. Press "Delete the message" again/, false],
    [500, /may already be deleted/, false],
    [404, /did not take this/, true],
  ]) {
    site.status = status;
    question.isFocused = false;
    await yes.press();
    assert.match(site.said, why);
    assert.equal(site.changes.at(-1), outcome, 'whether the outcome is known');
    assert.equal(question.isFocused, true);
    assert.deepEqual(texts(), range(2, 1));
  }
  site.status = undefined;
  // It was deleted then.
  site.messages = down(1, 1);
  await yes.press();
  assert.match(site.said, /^Deleted/);
  assert.deepEqual(texts(), range(1, 1));
});

test('a deletion after the session has ended asks for the key', async () => {
  const { site, items, remove } = list(down(2, 1));
  site.status = 401;
  await remove(items()[0]);
  assert.equal(site.isSignedOut, true);
  assert.equal(items().length, 2);
});

test('new messages are marked in words, and the site hears which were shown', async () => {
  const isNew = (item) => item.children[0].text === 'New';
  const all = down(60, 1).map((it) => ({
    ...it,
    // The newest of all came from another site.
    seen_at: Number(it.id) < 60 && Number(it.id) % 2 ? null : '',
  }));
  const { site, items, older } = list(all);
  const marked = () => items().map(isNew);
  const odd = (from, to) =>
    down(from, to)
      .map((it) => it.id)
      .filter((id) => Number(id) % 2);
  assert.deepEqual(site.asked, [['POST', 'seen', { ids: odd(59, 11) }]]);
  assert.deepEqual(
    marked(),
    Array.from({ length: 50 }, (_, n) => n % 2 === 1),
  );

  // They stay marked while the list is open: those that follow were seen by the
  // site a moment ago, and one long before.
  site.messages = all.map((it) => ({
    ...it,
    seen_at: it.id === '9' ? '2026-05-02T09:30:00+00:00' : (it.seen_at ?? LISTED_AT),
  }));
  await older.press();
  assert.deepEqual(marked().slice(50), [
    false,
    false,
    false,
    true,
    false,
    true,
    false,
    true,
    false,
    true,
  ]);
  assert.equal(site.asked.length, 2, 'there is nothing more to mark');
});

test('the new messages that are not shown yet stay new', async () => {
  const all = down(60, 1).map((it) => ({ ...it, seen_at: null }));
  const { site, items, older } = list(all);
  const ids = (from, to) => down(from, to).map((it) => it.id);
  assert.deepEqual(site.asked, [['POST', 'seen', { ids: ids(60, 11) }]]);
  assert.equal((await site.marking).status, 204, 'the page can wait for it');
  await older.press();
  assert.deepEqual(site.asked.at(-1), ['POST', 'seen', { ids: ids(10, 1) }]);
  assert.ok(items().every((it) => it.children[0].text === 'New'));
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
    assert.match(dateOf(time), /2027/);
    process.env.TZ = 'America/New_York';
    assert.match(dateOf(time), /2026/);
  } finally {
    if (zone === undefined) delete process.env.TZ;
    else process.env.TZ = zone;
  }
});
