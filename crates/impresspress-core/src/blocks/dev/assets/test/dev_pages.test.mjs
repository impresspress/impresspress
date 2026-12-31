// Run with: node --test crates/impresspress-core/src/blocks/dev/assets/test/dev_pages.test.mjs
//
// The workspace page of a sandbox of pages (`page.rs`'s `pages_body`). The
// script is the one every sandbox has; the compiler's pane and the ladder of an
// activation are not in the document. What is not there is not asked about.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { instantiate } from './harness.mjs';

const FILES = ['site/about.html', 'site/index.html', 'site/styles.css'].map((path) => ({
  path,
  sha256: 'a'.repeat(64),
  content: '',
}));

const LIVE = {
  runtime_generation: 1,
  active_generation: { id: 'generation-1' },
  activation: null,
};

/** The page as `pages_body` serves it, with the script composed without a compiler. */
const pagesPage = (options = {}) =>
  instantiate({
    absent: ['dev-progress-steps', 'dev-compile', 'dev-compile-block', 'dev-compiler-version'],
    compiler: null,
    workspace: FILES,
    status: LIVE,
    toolsManifest: { page_tools: [{ name: 'dev_export' }] },
    ...options,
  });

/** Long enough for every answer of the stub to have been dealt with. */
const settled = () => new Promise((resolve) => setTimeout(resolve, 20));

test('the page fills its panes and asks for nothing about a compiler', async () => {
  const { elements, fetchCalls } = pagesPage();
  await settled();

  assert.deepEqual(
    elements.get('dev-file-list').children.map((li) => li.children[0].textContent),
    FILES.map((file) => file.path)
  );
  assert.equal(elements.get('dev-export').disabled, false, 'there is a site to download');
  assert.deepEqual(
    elements.get('dev-console-tool').children.map((option) => option.value),
    ['dev_export']
  );
  assert.deepEqual(
    fetchCalls.map(([url]) => String(url)).sort(),
    ['/b/dev/api/export/form', '/b/dev/api/files', '/b/dev/api/status', '/b/dev/api/tools.json']
  );
  assert.doesNotMatch(elements.get('dev-log').textContent, /error|compiler/);
});

test('a change goes through without a ladder to draw it on', async () => {
  const { handle, elements, push } = pagesPage({
    endpoint: (url) =>
      url === '/b/dev/api/files/write'
        ? {
            body: {
              path: 'site/index.html',
              sha256: 'b'.repeat(64),
              generation: { id: 'generation-2' },
              progress: [{ phase: 'active', ms: 5, detail: '' }],
            },
          }
        : undefined,
  });
  await settled();
  await handle.openFile(FILES[1]);
  await handle.save();
  push({ type: 'dev-generation', id: 'generation-2', cause: 'site_write', changed_paths: ['site/index.html'] });
  await settled();
  const said = elements.get('dev-log').textContent;
  assert.match(said, /saved site\/index\.html/);
  assert.match(said, /live generation: generation-2/);
  assert.doesNotMatch(said, /error/);
});

test('a change that took the room of earlier versions says how many went', async () => {
  let dropped;
  const { handle, elements } = pagesPage({
    endpoint: (url) =>
      url === '/b/dev/api/files/write'
        ? { body: { ...FILES[1], generation: null, dropped_generations: dropped } }
        : undefined,
  });
  await settled();
  await handle.openFile(FILES[1]);
  const said = elements.get('dev-log');
  await handle.save();
  assert.doesNotMatch(said.textContent, /to make room/);
  dropped = 1;
  await handle.save();
  assert.match(said.textContent, /to make room, the oldest version was removed/);
  dropped = 3;
  await handle.save();
  assert.match(said.textContent, /to make room, the 3 oldest versions were removed/);
});

test('a new file is asked for in words about the site', async () => {
  const asked = [];
  const prompt = (words) => {
    asked.push(words);
    return null;
  };
  await pagesPage({ prompt }).handle.create();
  await instantiate({ prompt }).handle.create();
  assert.deepEqual(asked, [
    'Name of the new file, for example site/news.html',
    'New file path (site/... or blocks/<name>/...)',
  ]);
});

test('an address that names a pane shows it once the panes above are filled', async () => {
  const { elements } = pagesPage({ hash: '#dev-download' });
  await settled();
  assert.deepEqual(elements.get('dev-download').scrolledTo, [FILES.length]);

  // Nothing is named, or nothing that is there: the page stays where it is.
  for (const options of [{}, { hash: '#nowhere', absent: ['nowhere'] }]) {
    const { elements: others } = instantiate({ workspace: FILES, ...options });
    await settled();
    assert.ok([...others.values()].every((element) => element.scrolledTo.length === 0));
  }
});

/** The page after its session has ended, and what the next answers are. */
const signedOutPage = async (options = {}) => {
  const alerts = [];
  let status = 200;
  const opened = pagesPage({
    alert: (words) => alerts.push(words),
    endpoint: (url) =>
      url === '/b/dev/api/files/write'
        ? status === 401
          ? { status, body: { error: 'Unauthenticated', message: 'authentication required' } }
          : { body: { path: 'site/index.html', sha256: 'b'.repeat(64), generation: null } }
        : undefined,
    ...options,
  });
  const notice = opened.elements.get('dev-signed-out');
  notice.hidden = true;
  notice.textContent = 'You were signed out.';
  await settled();
  await opened.handle.openFile(FILES[1]);
  opened.elements.get('dev-editor-text').value = 'what was typed';
  return { ...opened, notice, alerts: opened.alerts ?? alerts, answer: (next) => { status = next; } };
};

test('a save after the session has ended says how to go on, and loses nothing', async () => {
  const { handle, elements, notice, alerts, answer } = await signedOutPage();
  answer(401);
  await handle.save();
  assert.equal(notice.hidden, false);
  assert.equal(
    elements.get('dev-save-status').textContent,
    'Saving site/index.html failed: you are signed out.'
  );
  assert.deepEqual(alerts, []);
  assert.equal(elements.get('dev-editor-text').value, 'what was typed');
  assert.match(elements.get('dev-webmcp-status').textContent, /Open \/b\/dev\/enter/);

  // Signed in again in another tab, which has the same cookies.
  answer(200);
  await handle.save();
  assert.equal(notice.hidden, true);
  assert.equal(elements.get('dev-save-status').textContent, 'Saved.');
  assert.equal(elements.get('dev-editor-text').value, 'what was typed');
  assert.match(elements.get('dev-log').textContent, /saved site\/index\.html/);
});

test('a tool call that finds the session ended shows the same notice', async () => {
  const { handle, elements, notice, answer } = await signedOutPage({
    toolsManifest: {
      tools: [
        {
          name: 'dev_write_file',
          description: 'Write a file.',
          inputSchema: { type: 'object', properties: {} },
          invocation: {
            method: 'post',
            path: '/b/dev/api/files/write',
            path_params: [],
            query_params: [],
            body_params: [],
          },
        },
      ],
    },
  });
  answer(401);
  elements.get('dev-console-tool').value = 'dev_write_file';
  handle.showConsoleTool();
  await handle.runConsoleTool();
  assert.equal(JSON.parse(elements.get('dev-console-result').textContent).isError, true);
  assert.equal(notice.hidden, false);
  assert.equal(elements.get('dev-editor-text').value, 'what was typed');
});
