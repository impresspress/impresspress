// Run with: node --test crates/impresspress-core/src/ui/assets/test/chrome_unsaved.test.mjs
//
// Pins `chrome.js` section 4's page-level half of the unsaved-changes guard: a
// `[data-unsaved-guard]` region shows its marker while a field differs from
// what was saved, and leaving it, by unload or by an htmx swap, asks first.
// The browser half (a real `beforeunload`, real htmx) is
// `crates/impresspress-web/tests/e2e/legal-editor.spec.ts`.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadChromeDom, tick } from './chrome_dom.mjs';

/** `#content` holding a guarded region with one field, and the confirm dialog. */
function guardedPage() {
  const page = loadChromeDom();
  const { el } = page;
  const marker = el('span', { 'data-unsaved-marker': '', hidden: '' });
  const field = el('textarea', { id: 'editor' });
  field.value = field.defaultValue = 'saved text';
  const region = el('div', { id: 'region', 'data-unsaved-guard': '' }, [marker, field]);
  const link = el('a', { href: '/elsewhere' });
  const sideList = el('div', { id: 'side' });
  const content = el('main', { id: 'content' }, [region, link, sideList]);
  page.body.appendChild(content);

  const cancel = el('button', { type: 'button', 'data-action': 'modal-close', autofocus: '' });
  const danger = el('button', { type: 'button', 'data-confirm-tone': 'danger', 'data-action': 'confirm-accept', hidden: '' });
  const primary = el('button', { type: 'button', 'data-confirm-tone': 'primary', 'data-action': 'confirm-accept', hidden: '' });
  const title = el('h2', { id: 'confirm-dialog-title' });
  const question = el('p', { id: 'confirm-dialog-question' });
  const dialog = el('dialog', { id: 'confirm-dialog' }, [title, question, cancel, danger, primary]);
  page.body.appendChild(dialog);
  return { page, region, marker, field, link, sideList, content, dialog, title, question, cancel, danger };
}

/** Whether unloading the page now would make the browser ask. */
function unloadAsks(page) {
  const e = page.event('beforeunload', { bubbles: false });
  page.window.dispatchEvent(e);
  return e.defaultPrevented;
}

test('the marker follows the fields: shown while one is changed, hidden once it is back', () => {
  const { page, marker, field } = guardedPage();
  page.type(field, 'edited');
  assert.equal(marker.hasAttribute('hidden'), false);
  page.type(field, 'saved text');
  assert.equal(marker.hasAttribute('hidden'), true);
});

test('unloading asks only while there are unsaved changes', () => {
  const { page, field } = guardedPage();
  assert.equal(unloadAsks(page), false);
  page.type(field, 'edited');
  assert.equal(unloadAsks(page), true);
});

test('markSaved settles what was sent; text typed since is still unsaved', () => {
  const { page, region, marker, field } = guardedPage();
  page.type(field, 'sent');
  page.type(field, 'sent and more');
  page.window.impresspressMarkSaved(region, [[field, 'sent']]);
  assert.equal(marker.hasAttribute('hidden'), false);
  assert.equal(unloadAsks(page), true);

  page.window.impresspressMarkSaved(region, [[field, 'sent and more']]);
  assert.equal(marker.hasAttribute('hidden'), true);
  assert.equal(unloadAsks(page), false);
});

test('text the browser restored on return is marked, though nothing was typed', () => {
  const { page, marker, field } = guardedPage();
  field.value = 'restored';
  page.window.dispatchEvent(page.event('pageshow', { bubbles: false }));
  assert.equal(marker.hasAttribute('hidden'), false);
});

test('an htmx swap that takes the region out asks, and Cancel keeps the page', async () => {
  const { page, field, link, content, dialog, title, cancel } = guardedPage();
  page.type(field, 'edited');
  const { event, issued } = page.htmx.confirm(link, null, content);
  assert.equal(event.defaultPrevented, true);
  await tick();
  assert.equal(dialog.open, true);
  assert.equal(title.textContent, 'Discard changes');

  page.click(cancel);
  await tick();
  assert.deepEqual(issued, []);
  assert.equal(unloadAsks(page), true, 'the changes are still guarded');
});

test('agreeing issues the request once, and a redirect it answers does not ask again', async () => {
  const { page, field, link, content, danger } = guardedPage();
  page.type(field, 'edited');
  const { issued } = page.htmx.confirm(link, null, content);
  await tick();
  page.click(danger);
  await tick();
  assert.deepEqual(issued, [true]);
  assert.equal(unloadAsks(page), false);

  // The request failed: the page, and the changes, are still there.
  page.htmx.afterRequest(link, false);
  assert.equal(unloadAsks(page), true);
});

test('an unchanged region, or a swap elsewhere on the page, is not asked about', () => {
  const { page, field, link, content, sideList } = guardedPage();
  assert.equal(page.htmx.confirm(link, null, content).event.defaultPrevented, false);
  page.type(field, 'edited');
  assert.equal(page.htmx.confirm(link, null, sideList).event.defaultPrevented, false);
});

test("a request with its own question asks that first, then about the changes", async () => {
  const { page, field, content, dialog, question, danger } = guardedPage();
  const button = page.el('button', {
    'hx-confirm': 'Delete it?',
    'data-confirm-label': 'Delete',
    'data-confirm-tone': 'danger',
  });
  content.appendChild(button);
  page.type(field, 'edited');
  const { issued } = page.htmx.confirm(button, 'Delete it?', content);
  assert.equal(question.textContent, 'Delete it?');
  page.click(danger);
  await tick();
  assert.equal(dialog.open, true);
  assert.match(question.textContent, /unsaved changes/);
  assert.deepEqual(issued, []);
  page.click(danger);
  await tick();
  assert.deepEqual(issued, [true]);
});
