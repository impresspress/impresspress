// What is taken as the address of a site (`address.js`). Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { hostToRead, isOnThisComputer, siteAddress, withoutSecrets } from './load.mjs';

const HERE = 'https://build.example';
const CODE = `code_${'7'.repeat(32)}`;
const KEY = `site_${'k'.repeat(32)}`;

function takes(cases) {
  for (const [typed, address] of cases) {
    assert.deepEqual(siteAddress(typed, HERE), { address }, typed);
  }
}
function refuses(typed, problem) {
  const said = siteAddress(typed, HERE);
  assert.deepEqual(Object.keys(said), ['problem'], typed);
  assert.match(said.problem, problem, typed);
}

test('a pasted link keeps the address and drops the code', () => {
  takes([
    [`http://localhost:8090/b/site#${CODE}`, 'http://localhost:8090'],
    [`  https://bakery.example/b/site#${CODE} `, 'https://bakery.example'],
    [`localhost:8090/b/site#${CODE}`, 'http://localhost:8090'],
    [`https://bakery.example/b/site%23${CODE}`, 'https://bakery.example'],
    ['https://bakery.example/about.html?a=b', 'https://bakery.example'],
  ]);
});

test('nothing that can be a secret stays', () => {
  for (const [typed, kept] of [
    [`http://localhost:8090/b/site#${CODE}`, 'http://localhost:8090/b/site'],
    [`http://localhost:8090/b/site#${CODE.slice(0, 12)}`, 'http://localhost:8090/b/site'],
    [`bakery.example ${CODE.toUpperCase()}`, 'bakery.example '],
    [CODE, ''],
    [KEY, ''],
    // With its mark or its line written another way, broken, or without its start.
    [`localhost:8090/b/site%23${CODE}`, 'localhost:8090/b/site'],
    [`localhost:8090/b/site/${CODE.replace('_', '%5F')}`, 'localhost:8090/b/site/'],
    [`localhost:8090 ${CODE.slice(0, 13)} ${CODE.slice(13)}`, 'localhost:8090 '],
    [KEY.slice(5), ''],
    [`localhost:8090/b/site/${CODE.slice(9)}`, 'localhost:8090/b/site/'],
    // Names of hosts can be long, and a page can have any name.
    [`https://${'0a'.repeat(16)}.example/a%20b`, `https://${'0a'.repeat(16)}.example/a%20b`],
    [`https://shop-${'0a'.repeat(16)}-1.example`, `https://shop-${'0a'.repeat(16)}-1.example`],
    ['https://site_map.example', 'https://site_map.example'],
  ]) {
    assert.equal(withoutSecrets(typed), kept);
  }
  refuses(CODE, /^Type the address of your site/);
  refuses(KEY, /^Type the address of your site/);
});

test('a bare name is https', () => {
  takes([
    ['bakery.example', 'https://bakery.example'],
    ['Bakery.Example:8443', 'https://bakery.example:8443'],
    ['10.example.com', 'https://10.example.com'],
    ['bakery.example/our bread', 'https://bakery.example'],
  ]);
});

test('plain http is only for this computer', () => {
  takes([
    ['http://localhost:8090', 'http://localhost:8090'],
    ['localhost:8091', 'http://localhost:8091'],
    ['localhost', 'http://localhost'],
    ['Localhost', 'http://localhost'],
    ['LOCALHOST:443', 'http://localhost:443'],
    ['localhost/b/site', 'http://localhost'],
    // Where a program listens for everybody, and no browser goes.
    ['0.0.0.0:8090', 'http://localhost:8090'],
    ['http://0.0.0.0:8090/b/site', 'http://localhost:8090'],
    ['[::]:8090', 'http://localhost:8090'],
    ['http://127.0.0.1:8090/', 'http://127.0.0.1:8090'],
    ['[::1]:8090', 'http://[::1]:8090'],
    ['https://localhost:8443', 'https://localhost:8443'],
  ]);
  for (const typed of ['http://bakery.example', 'http://localhost.example', 'HTTP://8.8.8.8']) {
    refuses(typed, /^This address has to start with https:\/\/\./);
  }
});

test('a home network address is explained', () => {
  for (const typed of [
    '192.168.1.20:8090',
    'http://192.168.1.20:8090',
    '10.0.0.4',
    '172.16.0.1',
    '100.64.0.1',
    'http://nas.local:8090',
    'nas:8090',
    'http://nas',
    '[fe80::1]:8090',
  ]) {
    refuses(typed, /^This address works only in your own network, and has no https\./);
  }
  // Somebody who has https there says so.
  takes([['https://nas.local', 'https://nas.local']]);
});

test('a name and password in an address are refused', () => {
  for (const typed of ['https://ann:secret@bakery.example', 'https://bank.example@evil.example', 'ann@bakery.example']) {
    refuses(typed, /has no @ in it/);
  }
});

test('this very page is refused', () => {
  const ours = /^This is the page where you build your site\. Type the address of your own site\.$/;
  refuses(HERE, ours);
  refuses(`${HERE}/b/dev/online`, ours);
  refuses('build.example', ours);
  assert.deepEqual(siteAddress('localhost:8083', 'http://localhost:8083').address, undefined);
});

test('what is no address is said to be none', () => {
  for (const typed of ['', '   ', 'my site', 'http://my site:8090', 'bakery', 'https://', 'javascript:alert(1)', 'ftp://bakery.example']) {
    refuses(typed, /^Type the address of your site, for example https:\/\/bakery\.example\.$/);
  }
});

test('a slip in https:// is named', () => {
  for (const typed of [
    'https//bakery.example',
    'https;//bakery.example',
    'https/bakery.example',
    'http.//localhost:8090',
    'https://https://bakery.example',
    'https://https//bakery.example',
  ]) {
    refuses(typed, /^An address starts with https:\/\/, with the colon and both slashes, and only once\./);
  }
  takes([
    ['https:/bakery.example', 'https://bakery.example'],
    ['https.example/https/', 'https://https.example'],
  ]);
});

test('a name in other letters is read beside the one the browser goes to', () => {
  const read = (typed) => hostToRead(siteAddress(typed, HERE).address, typed);
  const other = 'xn--bckerei-5wa.example';
  assert.equal(read('bäckerei.example'), `\u2068bäckerei.example\u2069 (${other})`);
  assert.equal(read(' https://bäckerei.example:8443/b/site'), `\u2068bäckerei.example:8443\u2069 (${other}:8443)`);
  // The first letter is a Cyrillic one.
  assert.match(read('аpple.example'), /\(xn--.*\.example\)$/);
  for (const typed of ['Bakery.example', other]) assert.equal(read(typed), typed.toLowerCase());
  // A soft hyphen is no letter, and nobody sees it.
  assert.equal(read('bak\u00adery.example'), 'bakery.example');
});

test('which addresses are of this computer', () => {
  for (const [address, isIt] of [
    ['http://localhost:8090', true],
    ['http://[::1]:8090', true],
    ['https://localhost.example', false],
  ]) {
    assert.equal(isOnThisComputer(address), isIt, address);
  }
});
