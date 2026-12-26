// The contact form element (`form.js`, served at /b/contact/form.js). Run with
// `node --test crates/impresspress-core/src/blocks/contact/assets/test/*.test.mjs`.
//
// What these pin is what a visitor meets: which fields there are, what is
// posted, what is said about each answer, and that nothing typed is lost to a
// message that was not sent.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = fs.readFileSync(path.join(here, '..', 'form.js'), 'utf8');

const TAG = 'impresspress-contact-form';
const SENT = 'Thank you. Your message was sent.';
const ON_DRAFT =
  'This site is a draft, so the message stayed in this browser. ' +
  'Open Messages in the bar at the bottom to read it.';
const NOT_SENT = 'Your message was not sent. Please check your connection and try again.';
const TOO_LONG = 'Your message is too long. Please keep it under 4,000 characters.';

// As much of an element as the form uses.
class StubElement {
  constructor(tag) {
    this.tag = tag;
    this.attributes = new Map();
    this.children = [];
    this.listeners = [];
    this.value = '';
    this.scrolledTo = 0;
  }
  get id() {
    return this.getAttribute('id') ?? '';
  }
  setAttribute(name, value) {
    this.attributes.set(name, String(value));
  }
  getAttribute(name) {
    return this.attributes.get(name) ?? null;
  }
  hasAttribute(name) {
    return this.attributes.has(name);
  }
  removeAttribute(name) {
    this.attributes.delete(name);
  }
  append(...children) {
    this.children.push(...children);
  }
  get textContent() {
    return this.children.map((it) => (typeof it === 'string' ? it : it.textContent)).join('');
  }
  set textContent(text) {
    this.children = text === '' ? [] : [text];
  }
  *descendants() {
    for (const child of this.children) {
      if (typeof child === 'string') continue;
      yield child;
      yield* child.descendants();
    }
  }
  find(matches) {
    return [...this.descendants()].filter(matches);
  }
  addEventListener(type, listener) {
    this.listeners.push({ type, listener });
  }
  scrollIntoView() {
    this.scrolledTo += 1;
  }
}

class StubHTMLElement extends StubElement {
  attachShadow(init) {
    this.shadowInit = init;
    this.shadowRoot = new StubElement('#shadow-root');
    return this.shadowRoot;
  }
}

class StubSheet {
  replaceSync(text) {
    this.text = text;
  }
}

// A page the script has run on, as the classic script it is, answering every
// post with `fetch`. An `old` browser cannot construct a style sheet.
function page(fetch, { old = false } = {}) {
  const defined = new Map();
  const frames = [];
  const world = vm.createContext({
    requestAnimationFrame: (run) => frames.push(run),
    customElements: {
      get: (name) => defined.get(name),
      define(name, constructor) {
        assert.ok(!defined.has(name), `${name} is defined once`);
        defined.set(name, constructor);
      },
    },
    HTMLElement: StubHTMLElement,
    document: {
      documentElement: new StubElement('html'),
      createElement: (tag) => new StubElement(tag),
      ...(old ? {} : { adoptedStyleSheets: [] }),
    },
    ...(old ? {} : { CSSStyleSheet: StubSheet }),
    URLSearchParams,
    fetch,
  });
  const names = Object.getOwnPropertyNames(world);
  const run = () => vm.runInContext(source, world);
  run();
  return { document: world.document, defined, frames, run, names, world };
}

// One form on such a page.
function formOn(on) {
  const element = new (on.defined.get(TAG))();
  const root = element.shadowRoot;
  const [form] = root.find((it) => it.tag === 'form');
  const field = (name) => root.find((it) => it.getAttribute('name') === name)[0];
  const part = (name) => root.find((it) => it.getAttribute('part') === name);
  return {
    element,
    root,
    form,
    field,
    part,
    said: () => part('status')[0].textContent,
    typed: () => ['name', 'email', 'message'].map((name) => field(name).value),
    type(name, email, message) {
      Object.assign(field('name'), { value: name });
      Object.assign(field('email'), { value: email });
      Object.assign(field('message'), { value: message });
    },
    // A click on Send; resolves when the answer has been dealt with.
    send() {
      const event = { prevented: false, preventDefault: () => (event.prevented = true) };
      const [{ type, listener }] = form.listeners;
      assert.equal(type, 'submit');
      return listener(event).then(() =>
        assert.ok(event.prevented, 'the browser does not leave the page'),
      );
    },
  };
}

const answering = (status, body) => async () => new Response(body, { status });
const HELLO = ['Ann', 'ann@example.test', 'Hello'];

test('the form has three fields', () => {
  const form = formOn(page(answering(201)));
  assert.equal(form.element.shadowInit.mode, 'open');
  assert.deepEqual(
    form.part('label').map((it) => [it.textContent, it.getAttribute('for')]),
    [
      ['Your name', 'name'],
      ['Your e-mail address', 'email'],
      ['Your message', 'message'],
    ],
  );
  assert.deepEqual(
    form.part('field').map((it) => [it.tag, it.id, it.getAttribute('name')]),
    [
      ['input', 'name', 'name'],
      ['input', 'email', 'email'],
      ['textarea', 'message', 'message'],
    ],
  );
  assert.equal(form.part('button')[0].textContent, 'Send message');
  assert.equal(form.part('status')[0].getAttribute('role'), 'status');
  assert.equal(form.part('form')[0], form.form);

  // And none that a visitor does not see: a password manager would fill it in.
  assert.equal(form.root.find((it) => ['input', 'textarea'].includes(it.tag)).length, 3);

  // The browser cuts a pasted text off at `maxlength` without a word, and
  // without `novalidate` it says what is wrong with an address itself.
  assert.deepEqual(form.root.find((it) => it.hasAttribute('maxlength')), []);
  assert.ok(form.form.hasAttribute('novalidate'));
});

test('the form has its look where a policy forbids inline styles, and in an old browser', () => {
  const on = page(answering(201));
  const [one, other] = [formOn(on), formOn(on)];
  const [sheet] = one.root.adoptedStyleSheets;
  assert.match(sheet.text, /\[aria-invalid\]/);
  assert.deepEqual(one.root.find((it) => it.tag === 'style'), [], 'such a policy ignores a <style>');
  assert.equal(other.root.adoptedStyleSheets[0], sheet, 'one sheet for all');

  const old = formOn(page(answering(201), { old: true }));
  assert.deepEqual(
    old.root.find((it) => it.tag === 'style').map((it) => it.textContent),
    [sheet.text],
  );
});

test('a message is posted as a form with its three fields, and thanked', async () => {
  const calls = [];
  const on = page(async (url, init) => {
    calls.push([url, init]);
    return new Response('{"received":true}', { status: 201 });
  });
  const form = formOn(on);
  form.type('Ann & Bo', 'ann@example.test', 'Hello,\nis this open? \u{1F600}');
  await form.send();

  assert.equal(calls.length, 1);
  const [url, init] = calls[0];
  assert.equal(url, '/b/contact/api/messages');
  assert.equal(init.method, 'POST');
  assert.equal(init.headers.Accept, 'application/json');
  assert.equal(
    new Request('https://example.test/', init).headers.get('Content-Type'),
    'application/x-www-form-urlencoded;charset=UTF-8',
  );
  assert.deepEqual([...new URLSearchParams(String(init.body))], [
    ['name', 'Ann & Bo'],
    ['email', 'ann@example.test'],
    ['message', 'Hello,\nis this open? \u{1F600}'],
  ]);

  assert.equal(form.said(), SENT);
  // After Firefox has scrolled to the emptied field, not before.
  const [status] = form.part('status');
  assert.equal(status.scrolledTo, 0);
  assert.equal(on.frames.length, 1);
  on.frames[0]();
  assert.equal(status.scrolledTo, 1, 'the answer is in view');
  assert.deepEqual(form.typed(), ['', '', '']);
});

test('a second click while the first is on its way sends nothing', async () => {
  const waiting = [];
  const form = formOn(page(() => new Promise((answer) => waiting.push(answer))));
  form.type(...HELLO);
  const [button] = form.part('button');

  const first = form.send();
  assert.equal(button.textContent, 'Sending…');
  assert.equal(button.getAttribute('aria-disabled'), 'true');
  await form.send();
  assert.equal(waiting.length, 1);
  assert.equal(form.said(), '');

  waiting[0](new Response(null, { status: 201 }));
  await first;
  assert.equal(form.said(), SENT);
  assert.equal(button.textContent, 'Send message');
  assert.ok(!button.hasAttribute('aria-disabled'));

  // And the next message goes out.
  form.type(...HELLO);
  form.send();
  assert.equal(waiting.length, 2);
  assert.equal(form.said(), '', 'the thanks for the last one are gone');
});

test('what is typed while a message is on its way stays', async () => {
  const waiting = [];
  const form = formOn(page((_url, init) => new Promise((answer) => waiting.push({ sent: init.body, answer }))));
  for (const [name, more] of [
    ['name', 'Ann Lee'],
    ['email', 'ann.lee@example.test'],
    ['message', 'Hello, and one more thing'],
  ]) {
    form.type(...HELLO);
    const sending = form.send();
    form.field(name).value = more;
    const { sent, answer } = waiting.pop();
    assert.deepEqual(['name', 'email', 'message'].map((it) => sent.get(it)), HELLO);
    answer(new Response(null, { status: 201 }));
    await sending;
    assert.equal(form.said(), SENT);
    const left = Object.fromEntries(['name', 'email', 'message'].map((it) => [it, form.field(it).value]));
    assert.deepEqual(left, { name: '', email: '', message: '', [name]: more });
  }

  // It goes out as a message of its own.
  form.field('name').value = 'Ann';
  form.field('email').value = 'ann@example.test';
  form.send();
  assert.equal(waiting.pop().sent.get('message'), 'Hello, and one more thing');
});

test('only a draft says where the message is', async () => {
  const taken = answering(201);
  const send = async (on) => {
    const form = formOn(on);
    form.type(...HELLO);
    await form.send();
    return form.said();
  };
  // The bar over a draft defines its element after the form has defined its own.
  const asDraft = (on, drawn = true) => {
    on.defined.set('impresspress-draft-bar', class { static drawn = drawn; });
    return on;
  };
  assert.equal(await send(asDraft(page(taken))), `${SENT} ${ON_DRAFT}`);
  assert.equal(await send(page(taken)), SENT);
  // In the workspace's preview there is no bar to lead to.
  assert.equal(
    await send(asDraft(page(taken), false)),
    `${SENT} This site is a draft, so the message stayed in this browser.`
  );

  // A page that was copied with the bar's element in it, and is online.
  const copied = page(taken);
  copied.document.documentElement.append(new StubElement('impresspress-draft-bar'));
  assert.equal(await send(copied), SENT);

  // A message that was not sent did not stay anywhere.
  assert.equal(await send(asDraft(page(answering(500)))), NOT_SENT);
});

test('a field that was refused is named and marked, and the text stays', async () => {
  for (const [typed, fields, said] of [
    [['', 'ann@example.test', 'Hello'], ['name'], 'Please fill in your name.'],
    [
      ['n'.repeat(101), 'ann@example.test', 'Hello'],
      ['name'],
      'Your name is too long. Please keep it under 100 characters.',
    ],
    [['Ann', 'a@', 'Hello'], ['email'], 'Please fill in a valid e-mail address.'],
    [['Ann', 'ann@example.test', ' \n '], ['message'], 'Please write a message.'],
    [['Ann', 'ann@example.test', 'm'.repeat(4001)], ['message'], TOO_LONG],
    [
      ['', '', ''],
      ['name', 'email', 'message'],
      'Please fill in your name. Please fill in a valid e-mail address. Please write a message.',
    ],
  ]) {
    const form = formOn(page(answering(400, JSON.stringify({ fields }))));
    form.type(...typed);
    await form.send();
    assert.equal(form.said(), said);
    assert.deepEqual(form.typed(), typed);
    for (const name of ['name', 'email', 'message']) {
      const wrong = fields.includes(name);
      const field = form.field(name);
      assert.equal(field.getAttribute('aria-invalid'), wrong ? 'true' : null, name);
      assert.equal(field.getAttribute('aria-describedby'), wrong ? 'status' : null, name);
    }
  }
});

test('the marks of the last try are gone in the next', async () => {
  const answers = [new Response('{"fields":["name"]}', { status: 400 }), new Response(null, { status: 201 })];
  const form = formOn(page(async () => answers.shift()));
  form.type('', 'ann@example.test', 'Hello');
  await form.send();
  assert.ok(form.field('name').hasAttribute('aria-invalid'));
  form.type(...HELLO);
  await form.send();
  assert.ok(!form.field('name').hasAttribute('aria-invalid'));
  assert.ok(!form.field('name').hasAttribute('aria-describedby'));
  assert.equal(form.said(), SENT);
});

test('a limit is said in words, and the text stays', async () => {
  const form = formOn(page(answering(429, '{}')));
  form.type(...HELLO);
  await form.send();
  assert.equal(form.said(), 'That is enough messages for now. Please try again in an hour.');
  assert.deepEqual(form.typed(), HELLO);
});

test('a post that is too large is a message that is too long', async () => {
  const form = formOn(page(answering(413, '{}')));
  form.type(...HELLO);
  await form.send();
  assert.equal(form.said(), TOO_LONG);
  assert.equal(form.field('message').getAttribute('aria-invalid'), 'true');
  assert.deepEqual(form.typed(), HELLO);
});

test('without an answer of the form the message was not sent, and the text stays', async () => {
  const noConnection = async () => {
    throw new TypeError('Failed to fetch');
  };
  for (const [what, fetch] of [
    ['no connection', noConnection],
    ['a refusal of the origin', answering(403, '{}')],
    ['a site without the form', answering(404, 'Not found')],
    ['a page of a host in between', answering(200, '<!doctype html>')],
    ['a fault', answering(500, '{}')],
    ['a runtime that is starting', answering(503, '')],
    ['a 400 of somebody else', answering(400, '<h1>Bad request</h1>')],
    ['a 400 with other names', answering(400, '{"fields":["phone"]}')],
    ['a 400 with no names', answering(400, '{"fields":[]}')],
  ]) {
    const form = formOn(page(fetch));
    form.type(...HELLO);
    await form.send();
    assert.equal(form.said(), NOT_SENT, what);
    assert.deepEqual(form.typed(), HELLO, what);
    assert.equal(form.part('button')[0].textContent, 'Send message', what);
  }
});

test('the script and the element may be on a page twice, and leave no name behind', async () => {
  const posted = [];
  const on = page(async (_url, init) => {
    posted.push(init.body.get('message'));
    return new Response(null, { status: 201 });
  });
  // A second run fails on a name the first one declared for the whole page.
  on.run();
  assert.deepEqual([...on.defined.keys()], [TAG]);
  assert.deepEqual(Object.getOwnPropertyNames(on.world), on.names);

  const [one, other] = [formOn(on), formOn(on)];
  one.type('Ann', 'ann@example.test', 'one');
  other.type('Bo', 'bo@example.test', 'other');
  await one.send();
  assert.deepEqual(posted, ['one']);
  assert.equal(other.said(), '');
  assert.deepEqual(other.typed(), ['Bo', 'bo@example.test', 'other']);
});
