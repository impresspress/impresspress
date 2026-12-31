// Run with: node --test crates/impresspress-core/src/blocks/dev/assets/test/dev_export.test.mjs
//
// `exportSite` — the download half of `dev_export`, which is the half no Rust
// test can reach.
//
// `blocks/dev/export.rs` owns everything about what the archive CONTAINS
// (`tests/dev_export.rs` reads a real zip back with the `zip` crate). What is
// left is what the page does with the response, and it is all browser
// behaviour: two requests in the right order, an object URL, an anchor with
// the right `download` name appended to the document and clicked, and the URL
// revoked afterwards rather than immediately. `dev-workspace.spec.ts` drives
// the same path end to end in a real browser and asserts on the downloaded
// file; this covers the parts that have nothing to do with a real file — the
// ordering, the filename, the deferred revoke, the button's one condition and
// the failure paths.
//
// See `harness.mjs` for how the tail is loaded without adding a test hook to
// the shipped file.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { instantiate } from './harness.mjs';

/** One macrotask, which is long enough for the tail's load-time work. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** An `ExportManifest` (`contracts.rs`), trimmed to what the page reads. */
const MANIFEST = {
  generation_id: 'a1b2c3d4e5f6a7b8',
  files: [
    { path: 'README.md', bytes: 2048 },
    { path: 'sw.js', bytes: 9000 },
    { path: 'seed/manifest.json', bytes: 512 }
  ],
  total_bytes: 11560,
  shell_files: 1,
  site_files: 1,
  blocks: 0,
  tables: { impresspress__products__products: 2 }
};

/** A stand-in for the archive body — the page never looks inside it. */
const ZIP = 'PK' + 'x'.repeat(96);

// What the archive endpoint answers a deployment that carries no export
// shell: a 503 `Unavailable` whose message names the shell and the build that
// makes one (`blocks/dev/export.rs`'s `Refusal::Shell`, worded by
// `export_shell_unavailable`; `tests/dev_export.rs` pins it in Rust), in the
// runtime's error shape (`wafer_block::http_codec::error_to_http_response`).
const SHELL_REFUSAL =
  'this sandbox cannot export: its export shell is not part of this deployment: its service ' +
  'worker handed initialize() no exportShell. The export shell is the site runtime an export ' +
  'ships; rebuild and redeploy the sandbox with examples/dev-sandbox/build.sh, which builds it.';
const REFUSED_ARCHIVE = {
  status: 503,
  body: JSON.stringify({ error: 'Unavailable', message: SHELL_REFUSAL })
};

test('exportSite asks for the manifest, then the archive, and downloads it', async () => {
  const { handle, fetchCalls, downloads } = instantiate({ exportManifest: MANIFEST });
  await settle();

  const manifest = await handle.exportSite();

  // The manifest is what the tool returns as `structuredContent`: an agent
  // that exported learns what it downloaded without a second call.
  assert.deepEqual(manifest, MANIFEST);

  // Manifest first, archive second. The order is load-bearing: the download's
  // filename comes out of the manifest, so a page that fetched the archive
  // first would hold megabytes while it worked out what to call it.
  const exportCalls = fetchCalls
    .map(([url]) => String(url))
    .filter((url) => url.startsWith('/b/dev/api/export'));
  assert.deepEqual(exportCalls, ['/b/dev/api/export/manifest', '/b/dev/api/export']);

  // One download, named after the first eight characters of the generation —
  // the same eight the `Content-Disposition` header uses (`export.rs`).
  assert.equal(downloads.length, 1);
  assert.equal(downloads[0].name, 'impresspress-site-a1b2c3d4.zip');
  // ...from an object URL over the blob, not from the endpoint URL: the
  // request that produced the bytes carried the session cookie, and a plain
  // link to `/b/dev/api/export` would be a second request the browser makes
  // on its own terms.
  assert.match(downloads[0].href, /^blob:/);
});

test('the object URL outlives the click rather than being revoked in the same turn', async () => {
  const { handle, downloads, revoked } = instantiate({
    exportManifest: MANIFEST,
    exportZip: { status: 200, body: ZIP }
  });
  await settle();

  await handle.exportSite();

  // Revoking in the same turn is the classic bug: `click()` starts the
  // download asynchronously and a URL revoked immediately can be gone before
  // the browser has read a byte of it.
  assert.deepEqual(revoked, []);
  await settle();
  assert.deepEqual(revoked, [], 'the revoke is deferred, not merely queued');
  // And the URL the anchor was given is the one over the blob the archive
  // response produced — which is what the deferred revoke will release.
  assert.equal(downloads[0].href, 'blob:fake/' + ZIP.length);
});

test('an instance with nothing published reports the refusal, not a broken download', async () => {
  // `exportManifest: null` is the 400 the endpoint answers before anything
  // has been published — the one refusal `exportSite` meets before it has
  // asked for a byte of archive.
  const { handle, downloads } = instantiate({ exportManifest: null });
  await settle();

  await assert.rejects(() => handle.exportSite(), /HTTP 400/);
  assert.deepEqual(downloads, [], 'a refused export must not start a download');
});

test('a failed archive request names the status and the server own message', async () => {
  const { handle, downloads } = instantiate({
    exportManifest: MANIFEST,
    exportZip: REFUSED_ARCHIVE
  });
  await settle();

  await assert.rejects(
    () => handle.exportSite(),
    (error) => {
      assert.match(error.message, /export failed: HTTP 503/);
      // The server's own message, not a bare status: "rebuild and redeploy
      // the sandbox with examples/dev-sandbox/build.sh" is the difference
      // between a bug report and a shrug.
      assert.ok(error.message.includes(SHELL_REFUSAL), error.message);
      return true;
    }
  );
  assert.deepEqual(downloads, []);
});

test('dev_export is a page-local tool whose result carries the manifest both ways', async () => {
  const { tools, downloads } = instantiate({
    hasModelContext: true,
    exportManifest: MANIFEST
  });
  await settle();

  const devExport = tools.get('dev_export');
  assert.ok(devExport, 'dev.js registers dev_export itself — it is not in tools.json');
  assert.equal(devExport.inputSchema.type, 'object');
  // An assistant must not take the download for a shop that is online.
  assert.match(devExport.description, /no order or message reaches the owner/);

  const result = await devExport.execute({});
  assert.ok(!result.isError, JSON.stringify(result));
  // Both halves, because an agent may read either: the text block is what a
  // client without `outputSchema` support shows, `structuredContent` what one
  // with it reads.
  assert.deepEqual(result.structuredContent, MANIFEST);
  assert.deepEqual(JSON.parse(result.content[0].text), MANIFEST);
  assert.equal(downloads.length, 1);
});

test('a failed export reaches the agent as isError, never as a silent success', async () => {
  const { tools } = instantiate({ hasModelContext: true, exportManifest: null });
  await settle();

  const result = await tools.get('dev_export').execute({});
  assert.equal(result.isError, true);
  assert.match(result.content[0].text, /^dev_export: /);
});

// ---- a refusal that names a file -------------------------------------------
//
// The export refuses a site whose files the exported worker would shadow, and
// the answer names the file, the URL and the rule (`export.rs`'s
// `ShadowedSiteFile`). That sentence is the whole of what the person can act
// on, so it has to arrive whole on every surface the page offers — and none of
// them is the handler: the button, the `dev_export` tool, and the
// `dev_export_manifest` tool run from WebMCP or from the Tool console.
//
// The body is not written here. It is the file
// `tests/dev_export.rs` compares the two routes' real answer with
// (`the_export_routes_answer_a_shadowed_site_file_with_a_400_that_names_it`),
// so these tests are fed what the handler says, not a paraphrase of it.
const SHADOWED = JSON.parse(
  fs.readFileSync(new URL('./fixtures/export-shadowed-site-file.json', import.meta.url), 'utf8')
);
const SHADOWED_REFUSAL = { status: 400, body: SHADOWED };

/** `dev_export_manifest` as `/b/dev/api/tools.json` publishes it. */
const MANIFEST_TOOL = {
  name: 'dev_export_manifest',
  description: 'What an export would contain.',
  inputSchema: { type: 'object', properties: {}, additionalProperties: false },
  outputSchema: { type: 'object' },
  invocation: {
    method: 'get',
    path: '/b/dev/api/export/manifest',
    path_params: [],
    query_params: [],
    body_params: []
  }
};

/**
 * The handler's answer, out of the text a tool result carries it in: both
 * tools put the response body after a prefix that says which request failed.
 */
function refusalIn(text, prefix) {
  assert.ok(text.startsWith(prefix), text);
  return JSON.parse(text.slice(prefix.length));
}

test('the fixture is the refusal these tests are about', () => {
  // A guard on the file, so a fixture regenerated from some other refusal
  // cannot leave the tests below passing on a message that names nothing.
  assert.match(SHADOWED.message, /"site\/manifest\.json"/);
  assert.match(SHADOWED.message, /"\/manifest\.json"/);
  assert.match(SHADOWED.message, /Delete the file or move it/);
});

test('dev_export passes on a refusal that names a file, whole, and downloads nothing', async () => {
  const { tools, downloads, fetchCalls, elements } = instantiate({
    hasModelContext: true,
    exportManifest: MANIFEST,
    exportRefusal: SHADOWED_REFUSAL
  });
  await settle();
  fetchCalls.length = 0;

  const result = await tools.get('dev_export').execute({});

  assert.equal(result.isError, true);
  assert.equal(result.structuredContent, undefined);
  assert.deepEqual(refusalIn(result.content[0].text, 'dev_export: HTTP 400: '), SHADOWED);
  // Refused at the manifest: the archive was never asked for, and nothing
  // was handed to the browser as a download.
  assert.deepEqual(
    fetchCalls.map(([url]) => String(url)).filter((url) => url.startsWith('/b/dev/api/export')),
    ['/b/dev/api/export/manifest']
  );
  assert.deepEqual(downloads, []);
  // The person watching the page is told the same thing the agent is.
  assert.ok(
    elements.get('dev-log').textContent.includes(JSON.stringify(SHADOWED.message).slice(1, -1)),
    elements.get('dev-log').textContent
  );
});

test('dev_export_manifest passes the same refusal on through WebMCP', async () => {
  const { tools } = instantiate({
    hasModelContext: true,
    toolsManifest: { tools: [MANIFEST_TOOL] },
    exportRefusal: SHADOWED_REFUSAL
  });
  await settle();

  const result = await tools.get('dev_export_manifest').execute({});

  assert.equal(result.isError, true);
  assert.deepEqual(refusalIn(result.content[0].text, 'Request failed (400): '), SHADOWED);
});

test('the Tool console shows that refusal for both export tools', async () => {
  // No WebMCP: the console is the only way this agent calls a tool.
  const { handle, elements } = instantiate({
    toolsManifest: { tools: [MANIFEST_TOOL] },
    exportRefusal: SHADOWED_REFUSAL
  });
  await settle();

  for (const [tool, prefix] of [
    ['dev_export_manifest', 'Request failed (400): '],
    ['dev_export', 'dev_export: HTTP 400: ']
  ]) {
    elements.get('dev-console-tool').value = tool;
    handle.showConsoleTool();
    await handle.runConsoleTool();

    const box = elements.get('dev-console-result');
    assert.equal(box.getAttribute('data-is-error'), 'true', tool);
    const report = JSON.parse(box.textContent);
    assert.equal(report.isError, true, tool);
    // What an agent reading the box gets: the handler's own answer, with the
    // file's name in it.
    assert.deepEqual(refusalIn(report.result, prefix), SHADOWED, tool);
    assert.equal(elements.get('dev-console-run').disabled, false, 'Run comes back on');
  }
});

test('the Export button’s own export rejects with that refusal and leaves no export in flight', async () => {
  const { handle, downloads } = instantiate({ exportRefusal: SHADOWED_REFUSAL });
  await settle();

  await assert.rejects(
    () => handle.exportSite(),
    (error) => {
      assert.deepEqual(refusalIn(error.message, 'HTTP 400: '), SHADOWED);
      return true;
    }
  );
  assert.deepEqual(downloads, []);
  assert.equal(handle.exportInFlight, null);
});

test('a second export joins the one in flight rather than starting another', async () => {
  // The archive request parks on this until the test releases it, which is
  // the only way to observe the page mid-export — nothing else in the harness
  // yields for long enough.
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const { handle, elements, fetchCalls, downloads } = instantiate({
    exportManifest: MANIFEST,
    exportGate: gate,
    status: {
      runtime_generation: 0,
      blocks: [],
      active_generation: { id: 'gen_1', cause: 'site_write', status: 'active' }
    }
  });
  await settle();

  const button = elements.get('dev-export');
  // Enabled to begin with: something is published.
  assert.equal(button.disabled, false);

  const first = handle.exportSite();
  await settle();

  // An export reads the whole shell twice and builds a multi-megabyte archive
  // in memory; a second one on top of it would do all that again for a
  // download the browser is about to replace anyway.
  assert.ok(handle.exportInFlight, 'an export is in flight');
  assert.equal(button.disabled, true);
  assert.match(button.title, /in progress/i);

  // The BUTTON is disabled, but the button is not the only caller: a
  // `dev_export` tool call racing a click reaches `exportSite` directly. It
  // gets the running export's own promise back — the same object — and starts
  // nothing.
  const second = handle.exportSite();
  assert.equal(second, first, 'the second call is the first call');
  await settle();

  // A status poll landing mid-export must NOT re-enable the button — one
  // owner decides, and it knows about both facts.
  handle.updateExportButton();
  assert.equal(button.disabled, true);

  release();
  assert.deepEqual(await second, await first, 'and resolves to the same manifest');

  assert.equal(handle.exportInFlight, null);
  assert.equal(button.disabled, false);
  assert.equal(button.title, '');
  // One download and one pair of requests for the two calls, not two of each.
  assert.equal(downloads.length, 1);
  const exportCalls = fetchCalls
    .map(([url]) => String(url))
    .filter((url) => url.startsWith('/b/dev/api/export'));
  assert.deepEqual(exportCalls, ['/b/dev/api/export/manifest', '/b/dev/api/export']);
});

test('a failed export gives the button back', async () => {
  // The guard must be released on EVERY exit. A refusal that left the button
  // disabled would take the feature away for the life of the page — a worse
  // outcome than the refusal itself.
  const { handle, elements } = instantiate({
    exportManifest: MANIFEST,
    exportZip: REFUSED_ARCHIVE,
    status: {
      runtime_generation: 0,
      blocks: [],
      active_generation: { id: 'gen_1', cause: 'site_write', status: 'active' }
    }
  });
  await settle();

  await assert.rejects(() => handle.exportSite());

  assert.equal(handle.exportInFlight, null);
  const button = elements.get('dev-export');
  assert.equal(button.disabled, false);
  assert.equal(button.title, '');
});

test('the Export button is disabled until a generation is live', async () => {
  // A fresh instance: the status carries no `active_generation`, and
  // `renderStatus` is what decides — the endpoint would answer 400.
  const { elements } = instantiate({ status: { runtime_generation: 0, blocks: [] } });
  await settle();

  const button = elements.get('dev-export');
  assert.equal(button.disabled, true);
  assert.match(button.title, /Nothing published yet/);
});

test('the Export button is enabled once something has been published', async () => {
  const { elements } = instantiate({
    status: {
      runtime_generation: 0,
      blocks: [],
      active_generation: { id: 'gen_1', cause: 'site_write', status: 'active' }
    }
  });
  await settle();

  const button = elements.get('dev-export');
  assert.equal(button.disabled, false);
  assert.equal(button.title, '');
});

// ---- the contact form in a download ----------------------------------------
//
// Only the page of a sandbox of pages has the question (`page.rs`'s
// `form_choice`).

const LIVE = {
  runtime_generation: 0,
  blocks: [],
  active_generation: { id: 'gen_1', cause: 'site_write', status: 'active' }
};
const WITH_A_FORM = { pages: ['contact.html'], stays: [], look_at: [] };
const NOT_AN_ADDRESS = 'This is not an e-mail address.';

const pagesPage = async (options = {}) => {
  const page = instantiate({
    absent: ['dev-progress-steps', 'dev-compile', 'dev-compile-block', 'dev-compiler-version'],
    compiler: null,
    exportManifest: MANIFEST,
    status: LIVE,
    toolsManifest: { page_tools: [{ name: 'dev_export' }] },
    ...options
  });
  await settle();
  await settle();
  const said = () => page.elements.get('dev-download-status').textContent;
  /** The archives that were asked for: `null` is one of the site as it is. */
  const asked = () =>
    page.fetchCalls
      .filter(([url]) => String(url) === '/b/dev/api/export')
      .map(([, init]) => (init.method === 'POST' ? JSON.parse(init.body) : null));
  return { ...page, said, asked };
};

test('without a form it downloads at once', async () => {
  const { handle, elements, downloads, said, asked } = await pagesPage();
  assert.equal(elements.get('dev-form-choice').hidden, true);
  await handle.downloadSite();
  assert.deepEqual(asked(), [null]);
  assert.equal(downloads.length, 1);
  assert.equal(said(), 'The download has started.');
});

test('with a form it waits for a choice', async () => {
  const { handle, elements, downloads, said, asked } = await pagesPage({ exportForm: WITH_A_FORM });
  assert.equal(elements.get('dev-form-choice').hidden, false, 'asked before the button is pressed');
  await handle.downloadSite();
  assert.deepEqual(asked(), []);
  assert.deepEqual(downloads, []);
  assert.equal(said(), 'Choose what the download has in place of the contact form.');

  for (const [id, request] of [
    ['dev-form-keep', { form: 'keep' }],
    ['dev-form-leave-out', { form: 'leave_out' }],
    ['dev-form-mail', { form: 'mail', mail: 'hello@bakery.example' }]
  ]) {
    for (const other of ['dev-form-keep', 'dev-form-leave-out', 'dev-form-mail']) {
      elements.get(other).checked = other === id;
    }
    elements.get('dev-form-address').value = 'hello@bakery.example';
    // What was said goes with the choice it was about.
    elements.get('dev-form-choice').listeners.input();
    assert.equal(said(), '');
    await handle.downloadSite();
    assert.deepEqual(asked().at(-1), request);
    assert.equal(said(), 'The download has started.');
  }
  assert.equal(downloads.length, 3);
});

test('the key that sends a form downloads, and sends no form', async () => {
  const { elements, downloads } = await pagesPage();
  const { submit } = elements.get('dev-download-form').listeners;
  let prevented = 0;
  const event = { preventDefault: () => (prevented += 1) };
  submit(event);
  await settle();
  await settle();
  elements.get('dev-export').disabled = true;
  submit(event);
  await settle();
  await settle();
  assert.equal(prevented, 2);
  assert.equal(downloads.length, 1, 'not while the button cannot be pressed');
});

test('a wrong address is said beside the field', async () => {
  const { handle, elements, downloads, said } = await pagesPage({
    exportForm: WITH_A_FORM,
    exportZip: {
      status: 400,
      body: JSON.stringify({ error: 'InvalidArgument', message: NOT_AN_ADDRESS })
    }
  });
  const field = elements.get('dev-form-address');
  const beside = elements.get('dev-form-address-error');
  elements.get('dev-form-mail').checked = true;
  field.value = 'hello@';
  await handle.downloadSite();
  assert.equal(beside.textContent, NOT_AN_ADDRESS);
  assert.equal(field.getAttribute('aria-invalid'), 'true');
  assert.equal(field.focused, true);
  assert.equal(said(), '');
  assert.deepEqual(downloads, []);

  elements.get('dev-form-choice').listeners.input();
  assert.equal(beside.textContent, '');
  assert.equal(field.getAttribute('aria-invalid'), 'false');
});

test('pages that still speak of the form are named after the download', async () => {
  for (const [form, id, words] of [
    [{ pages: ['a.html'], stays: [], look_at: ['b.html'] }, 'dev-form-leave-out',
      ' Look at b.html: it may still speak of the form.'],
    [{ pages: ['a.html'], stays: [], look_at: ['a.html', 'b.html'] }, 'dev-form-leave-out',
      ' Look at a.html, b.html: they may still speak of the form.'],
    [{ pages: ['a.html', 'b.html'], stays: ['a.html', 'b.html'], look_at: ['c.html'] },
      'dev-form-leave-out',
      ' The contact form is still in a.html, b.html, because its end is missing there or the ' +
        'page is not saved as UTF-8. Look at c.html: it may still speak of the form.'],
    [{ pages: ['a.html'], stays: ['a.html'], look_at: [] }, 'dev-form-mail',
      ' The contact form is still in a.html, because its end is missing there or the page ' +
        'is not saved as UTF-8.'],
    [{ pages: ['a.html'], stays: ['a.html'], look_at: ['b.html'] }, 'dev-form-keep', ''],
    [{ pages: [], stays: [], look_at: ['b.html'] }, 'dev-form-keep',
      ' Look at b.html: it may lead to the contact form, which works only with ImpressPress ' +
        'behind the site.'],
    // Nothing to choose, and still something to say.
    [{ pages: [], stays: ['a.html'], look_at: [] }, 'dev-form-keep',
      ' The contact form is still in a.html, because its end is missing there or the page ' +
        'is not saved as UTF-8. It works only with ImpressPress behind the site.'],
    [{ pages: [], stays: ['a.html'], look_at: ['b.html'] }, 'dev-form-keep',
      ' The contact form is still in a.html, because its end is missing there or the page ' +
        'is not saved as UTF-8. Look at b.html: it may lead to the contact form, which works ' +
        'only with ImpressPress behind the site.']
  ]) {
    const { handle, elements, said } = await pagesPage({ exportForm: form });
    elements.get(id).checked = true;
    await handle.downloadSite();
    assert.equal(said(), 'The download has started.' + words);
  }
});

test('a page that got the form a moment ago is asked about', async () => {
  let form = { pages: [], stays: [], look_at: [] };
  const { handle, elements, downloads, said, push } = await pagesPage({ exportForm: () => form });
  form = WITH_A_FORM;
  await handle.downloadSite();
  assert.equal(elements.get('dev-form-choice').hidden, false);
  assert.match(said(), /^Choose/);
  assert.deepEqual(downloads, []);

  // And one that lost it is not, as soon as the change is live.
  form = { pages: [], stays: [], look_at: [] };
  push({ type: 'dev-generation', id: 'gen_2', cause: 'site_write', changed_paths: [] });
  await settle();
  await settle();
  assert.equal(elements.get('dev-form-choice').hidden, true);
});

test('a download that does not work says why and can be tried again', async () => {
  const lost = 'this site cannot be exported: index.html is damaged. Write it again.';
  for (const [refusal, words] of [
    [{ status: 500, body: { error: 'DataLoss', message: lost } }, lost],
    [{ status: 401, body: { error: 'Unauthenticated', message: 'authentication required' } },
      'you are signed out.'],
    [{ status: 502, body: 'bad gateway' }, 'something went wrong. Try again.']
  ]) {
    const { handle, elements, said } = await pagesPage({ exportRefusal: refusal });
    await handle.downloadSite();
    assert.equal(said(), 'The download did not work: ' + words);
    assert.equal(elements.get('dev-export').disabled, false);
  }
});

test('the tool keeps the form and says so', async () => {
  const { tools, downloads, asked } = await pagesPage({
    hasModelContext: true,
    exportForm: WITH_A_FORM
  });
  const result = await tools.get('dev_export').execute({});
  assert.ok(!result.isError, JSON.stringify(result));
  assert.deepEqual(asked(), [null]);
  assert.equal(downloads.length, 1);
  const report = {
    ...MANIFEST,
    contact_form:
      'The contact form is in it, and works only on a server with ImpressPress. For other ' +
      'hosting your user downloads it on the workspace page, where they choose what replaces it.'
  };
  assert.deepEqual(result.structuredContent, report);
  assert.deepEqual(JSON.parse(result.content[0].text), report);
});

test('the tool promises no choice where there is none', async () => {
  const { tools } = await pagesPage({
    hasModelContext: true,
    exportForm: { pages: [], stays: ['a.html'], look_at: [] }
  });
  const { structuredContent } = await tools.get('dev_export').execute({});
  assert.equal(
    structuredContent.contact_form,
    'The contact form is still in a.html, because its end is missing there or the page is not ' +
      'saved as UTF-8. It works only with ImpressPress behind the site.'
  );
});

test('a tool call during a download with a choice gets a download of its own', async () => {
  let release;
  const exportGate = new Promise((resolve) => (release = resolve));
  const { handle, elements, tools, downloads, asked } = await pagesPage({
    hasModelContext: true,
    exportForm: WITH_A_FORM,
    exportGate
  });
  elements.get('dev-form-leave-out').checked = true;
  const mine = handle.downloadSite();
  await settle();
  const tool = tools.get('dev_export').execute({});
  await settle();
  assert.deepEqual(asked(), [{ form: 'leave_out' }]);
  release();
  await Promise.all([mine, tool]);
  assert.deepEqual(asked(), [{ form: 'leave_out' }, null]);
  assert.equal(downloads.length, 2);
});

test('the button gets the focus back that it lost while it worked', async () => {
  const { handle, elements, document } = await pagesPage();
  const button = elements.get('dev-export');
  document.activeElement = elements.get('dev-form-address');
  await handle.downloadSite();
  assert.equal(button.focused, false, 'it is somewhere else');
  document.activeElement = document.body;
  await handle.downloadSite();
  assert.equal(button.focused, true);
});
