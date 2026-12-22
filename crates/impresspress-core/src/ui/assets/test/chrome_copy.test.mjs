// Run with: node --test crates/impresspress-core/src/ui/assets/test/chrome_copy.test.mjs
//
// Pins chrome.js's one copy routine (`copy-text`, `window.impresspressCopy`):
// a text that cannot be copied is shown, selected, and never dropped silently.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadChromeDom, tick } from './chrome_dom.mjs';

const refusing = {
  writeText: async () => {
    throw new Error('NotAllowedError');
  },
};

/** A page with a secret, its Copy button, and `components::copy_dialog`. */
function pageWithSecret(options) {
  const page = loadChromeDom(options);
  const secret = page.el('code', { id: 'secret' });
  secret.textContent = 'sk_1';
  const button = page.el('button', { 'data-action': 'copy-text', 'data-copy-source': 'secret' });
  button.textContent = 'Copy';
  const field = page.el('textarea', { id: 'copy-dialog-text', readonly: '' });
  const dialog = page.modal('copy-dialog', [field]);
  for (const node of [secret, button, dialog]) page.body.appendChild(node);
  return { page, button, field, dialog };
}

test('copy-text copies the text and says so on the button', async () => {
  const written = [];
  const { page, button, dialog } = pageWithSecret({
    clipboard: { writeText: async (text) => written.push(text) },
  });
  page.click(button);
  await tick();
  assert.deepEqual(written, ['sk_1']);
  assert.equal(button.textContent, 'Copied');
  assert.equal(dialog.open, false);
});

for (const [why, options] of [
  ['with no clipboard', {}],
  ['when the clipboard refuses', { clipboard: refusing }],
]) {
  test(`${why}, copy-text shows the text selected in the copy dialog`, async () => {
    const { page, button, field, dialog } = pageWithSecret(options);
    button.focus();
    page.click(button);
    await tick();
    assert.equal(button.textContent, 'Copy');
    assert.equal(dialog.open, true);
    assert.equal(field.value, 'sk_1');
    assert.equal(field.value, field.defaultValue, 'not unsaved input');
    assert.equal(page.doc.activeElement, field);
    assert.equal(field.selected, 1);

    dialog.close();
    await tick();
    assert.equal(field.value, '', 'a secret does not stay in the page');
    assert.equal(page.doc.activeElement, button);
  });
}

test('a text already in a field is selected there, with a toast', async () => {
  const { page, dialog } = pageWithSecret({});
  const url = page.el('input', { id: 'share-url', value: 'https://files.example.com/x' });
  const button = page.el('button', { 'data-action': 'copy-text', 'data-copy-source': 'share-url' });
  page.body.appendChild(url);
  page.body.appendChild(button);
  page.click(button);
  await tick();
  assert.equal(dialog.open, false);
  assert.equal(page.doc.activeElement, url);
  assert.equal(url.selected, 1);
  assert.equal(page.toastContainer.children.length, 1);
});

test('impresspressCopy answers whether it copied', async () => {
  const { page } = pageWithSecret({ clipboard: { writeText: async () => {} } });
  assert.equal(await page.window.impresspressCopy('x'), true);
  const without = pageWithSecret({});
  assert.equal(await without.page.window.impresspressCopy('x'), false);
  assert.equal(without.field.value, 'x');
});

test('asked again before the last closing has landed, the dialog shows the text again', async () => {
  const { page, button, field, dialog } = pageWithSecret({});
  page.click(button);
  await tick();
  dialog.close();
  // The `close` event is still queued, and the clipboard refuses at once.
  page.click(button);
  await Promise.resolve().then(() => {}).then(() => {});
  assert.equal(dialog.open, true, 'open again before the event');
  assert.equal(field.value, 'sk_1');
  await tick();
  assert.equal(dialog.open, true);
  assert.equal(field.value, 'sk_1', 'the late event clears nothing');
  assert.equal(page.doc.activeElement, field);
  dialog.close();
  await tick();
  assert.equal(field.value, '');
});
