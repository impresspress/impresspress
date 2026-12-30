// Where pages lead (`leads.js`): what is compared, and what is said about an
// address. What is a link in a page is in the browser test.
import test from 'node:test';
import assert from 'node:assert/strict';
import { describeLead, leadsOf, newLeads, refreshesTo } from './load.mjs';

const ORIGIN = 'https://bakery.example';
const bytes = (text) => new TextEncoder().encode(text).buffer;
const file = (path, ...addresses) => ({
  path,
  sha256: path,
  bytes: bytes(addresses.map((it) => `<a href="${it}">write to us</a>`).join('')),
});
const NOTHING = { added: [], changed: [], removed: [] };

/** What is new in `files`, when `online` are the files that the site has. */
async function look({ files, online = [], check, read, isWanted = () => true }) {
  const asked = [];
  const given = (sha256) => ({
    status: 200,
    bytes: online.find((it) => it.path === sha256).bytes,
  });
  const result = await newLeads({
    files,
    online,
    check: { ...NOTHING, ...check },
    origin: ORIGIN,
    isWanted,
    read: async (sha256) => {
      asked.push(sha256);
      return (read ?? given)(sha256);
    },
  });
  return { ...result, asked, to: result?.leads.map((it) => it.to.href) };
}

test('a swapped mail address is listed, and one that was there is not', async () => {
  const { to } = await look({
    files: [file('a.html', 'mailto:info@bakery.example.org', 'tel:5550142')],
    online: [file('a.html', 'mailto:info@bakery.example', 'tel:5550142')],
    check: { changed: ['a.html'] },
  });
  assert.deepEqual(to, ['mailto:info@bakery.example.org']);
});

test('addresses are compared as a browser reads them', async () => {
  const { to } = await look({
    files: [file('a/b.html', ' HTTPS://Else.example:443/x/../y ', '//else.example/y', '../c.html')],
    online: [file('a/b.html', 'https://else.example/y')],
    check: { changed: ['a/b.html'] },
  });
  assert.deepEqual(to, []);
});

test('an address is known from any page that is online', async () => {
  const files = [file('new.html', 'https://a.example', 'https://b.example'), file('same.html')];
  const online = [
    file('same.html'),
    file('gone.html', 'https://a.example'),
    file('drawing.svg', 'https://b.example'),
    file('photo.png'),
  ];
  const { to, asked } = await look({
    files,
    online,
    check: {
      added: ['new.html'],
      removed: ['gone.html', 'drawing.svg', 'photo.png'],
    },
  });
  assert.deepEqual(to, []);
  assert.deepEqual(asked, ['gone.html', 'drawing.svg']);
});

test('files that cannot be looked into are named', async () => {
  const { closed, leads } = await look({
    files: [file('menu.pdf'), file('old.pdf'), file('a.css', 'https://a.example')],
    check: { added: ['menu.pdf', 'a.css'] },
  });
  assert.deepEqual([closed, leads], [['menu.pdf'], []]);
});

test('nobody waits for a look that is not wanted any more', async () => {
  const { asked, leads } = await look({
    files: [file('a.html', 'https://a.example')],
    online: [file('a.html')],
    check: { changed: ['a.html'] },
    isWanted: () => false,
  });
  assert.deepEqual([asked, leads], [[], undefined]);
});

test('the page gets a turn while many files are looked at', async (t) => {
  let now = 0;
  t.mock.method(performance, 'now', () => (now += 100));
  let isWanted = true;
  setTimeout(() => (isWanted = false));
  const names = Array.from({ length: 20 }, (_, n) => `${n}.html`);
  const { leads } = await look({
    files: names.map((name) => file(name, 'https://a.example')),
    check: { added: names },
    isWanted: () => isWanted,
  });
  assert.equal(leads, undefined);
});

test('own addresses and scripts lead to nobody else', () => {
  const own = ['/x', `${ORIGIN}/x`, '#menu', '', 'javascript:void(0)', 'https://[broken'];
  assert.equal(leadsOf(file('a.html', ...own), ORIGIN).found.size, 0);
  assert.equal(leadsOf(file('a.html', 'http://bakery.example/x'), ORIGIN).found.size, 1);
});

test('the address of a refresh is read as a browser reads it', () => {
  for (const [content, address] of [
    ['0;url=https://a.example', 'https://a.example'],
    ['5; URL = "https://a.example/b c" x', 'https://a.example/b c'],
    [" 0 , 'https://a.example'", 'https://a.example'],
    ['.5 https://a.example', 'https://a.example'],
    ['0;https://a.example', 'https://a.example'],
    ['0', null],
    ['0;', null],
    ['x;url=https://a.example', null],
    ['0url=https://a.example', null],
  ]) {
    assert.equal(refreshesTo(content), address, content);
  }
});

test('whose address it is comes first', () => {
  const said = (kind, address, on = ['a.html']) => {
    const { label, whom, address: whole } = describeLead({ kind, to: new URL(address), on });
    return [label + whom, whole];
  };
  assert.deepEqual(said('web', 'https://a.example'), ['Link to a.example', '']);
  assert.deepEqual(said('web', 'https://bakery.example@evil.example/login'), [
    'Link to evil.example',
    'https://bakery.example@evil.example/login',
  ]);
  assert.deepEqual(said('web', 'http://b\u0430kery.example/'), [
    'Link to xn--bkery-4ve.example',
    'http://xn--bkery-4ve.example/',
  ]);
  assert.deepEqual(
    said('form', 'https://a.example/x')[0],
    'Named in a form, which sends nothing on your site: a.example',
  );
  assert.deepEqual(said('phone', 'tel:+4930123'), ['Phone call to +4930123', '']);
  assert.deepEqual(said('other', 'whatsapp://send?x=1')[0], 'Link to whatsapp://send?x=1');
  assert.deepEqual(said('mail', 'mailto:info@a.example?subject=Hello&%62cc=evil@b.example'), [
    'E-mail to info@a.example, evil@b.example',
    'mailto:info@a.example?subject=Hello&%62cc=evil@b.example',
  ]);

  const long = `https://a.example/${'x'.repeat(5000)}`;
  const [whom, whole] = said('web', long);
  assert.equal(whom, 'Link to a.example');
  assert.match(whole, /^https:\/\/a\.example\/x+… \(5.018 characters\)$/);
  assert.ok(whole.length < 350);

  const { on } = describeLead({
    kind: 'web',
    to: new URL('https://a.example'),
    on: ['a', 'b', 'c'],
  });
  assert.equal(on, 'On \u2068a\u2069 and 2 more');
});

test('everybody whom a mail goes to is named, once and whole', () => {
  const whom = (address) => describeLead({ kind: 'mail', to: new URL(address), on: ['a'] }).whom;
  const often = Array(15).fill('info@a.example').join(',');
  assert.equal(whom(`mailto:${often}?bcc=evil@b.example`), 'info@a.example, evil@b.example');
  assert.equal(
    whom('mailto:Info@a.example,%69nfo@a.example%2C%20c@c.example;d@d.example?to=info@A.example'),
    'Info@a.example, c@c.example, d@d.example',
  );
  const many = Array.from({ length: 50 }, (_, n) => `somebody-${n}@a.example`);
  assert.equal(whom(`mailto:${many}?cc=evil@b.example`), [...many, 'evil@b.example'].join(', '));
  assert.equal(whom('mailto:%FF@a.example'), '%FF@a.example');
  assert.equal(whom('mailto:b%D0%B0kery@a.example'), 'b%D0%B0kery@a.example');
  assert.equal(whom('mailto:?subject=Hello'), 'mailto:?subject=Hello');
});
