// `leaveSignedIn`, how the login and signup pages leave once they have signed
// the visitor in (`pages/mod.rs`'s `signed_in_script`, which is this
// directory's `signed_in.js` verbatim). A navigation that turns into a
// download leaves the page where it was, and nothing tells the script.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = fs.readFileSync(path.join(here, '..', 'signed_in.js'), 'utf8');

/// The page as the script finds it, and `pass()` for the delay to run out.
function signedIn(redirect, answer) {
  const element = (id) => ({
    id,
    value: '',
    hidden: true,
    textContent: '',
    attributes: {},
    setAttribute(name, value) { this.attributes[name] = value; },
    focus() { page.focused = id; }
  });
  const byId = Object.fromEntries(
    ['redirect', 'signed-in', 'signed-in-message', 'signed-in-continue'].map((id) => [id, element(id)])
  );
  byId.redirect.value = redirect;
  const form = { ...element('form'), hidden: false };
  const visited = [];
  const timers = [];
  const page = { byId, form, visited, focused: null, pass: () => timers.forEach((run) => run()) };
  const window = { location: { set href(to) { visited.push(to); } } };
  const document = {
    getElementById: (id) => byId[id],
    querySelectorAll: (selector) => {
      assert.equal(selector, '[data-until-signed-in]');
      return [form];
    }
  };
  const setTimeout = (run, ms) => {
    assert.ok(ms >= 1000, 'an ordinary page has time to answer first');
    timers.push(run);
  };
  new Function('window', 'document', 'setTimeout', `${source}\nreturn leaveSignedIn;`)(
    window, document, setTimeout
  )(answer);
  return page;
}

test('goes to the return address, and says nothing while it may still leave', () => {
  const page = signedIn('/b/storage/', { default_redirect: '/b/admin/' });
  assert.deepEqual(page.visited, ['/b/storage/']);
  assert.equal(page.form.hidden, false);
  assert.equal(page.byId['signed-in'].hidden, true);
});

test('without a return address goes where the sign-in says, or home', () => {
  assert.deepEqual(signedIn('', { default_redirect: '/b/admin/' }).visited, ['/b/admin/']);
  assert.deepEqual(signedIn('', {}).visited, ['/']);
});

test('still showing after the delay, says so and offers the way on without taking it', () => {
  const page = signedIn('/b/storage/files/b/a.txt?download=1', { default_redirect: '/b/admin/' });
  page.pass();
  assert.equal(page.form.hidden, true);
  assert.equal(page.byId['signed-in'].hidden, false);
  assert.equal(page.byId['signed-in-message'].hidden, false);
  assert.match(page.byId['signed-in-message'].textContent, /signed in.*download/);
  assert.equal(page.byId['signed-in-continue'].attributes.href, '/b/admin/');
  assert.equal(page.focused, 'signed-in-continue');
  assert.deepEqual(page.visited, ['/b/storage/files/b/a.txt?download=1'], 'one navigation');
});
