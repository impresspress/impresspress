// Shared harness for `dev.js` unit tests (`node --test
// crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`).
//
// `dev.js` is authored as a TAIL with nothing on `window` by design (see the
// file's own header comment) — there is no export to import here the way
// `impresspress-browser/js/test` imports `bridge.js`'s real functions. So
// this harness does the same thing `blocks/dev/assets.rs::dev_js()` does —
// read the tail's source and wrap it in an IIFE — except this wrapper is
// test-only and closes over a returned handle instead of discarding the
// closure, which is how the tail's internal state and functions are reached
// without adding a single test hook to the shipped file.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const tail = fs.readFileSync(path.join(here, '..', 'dev.js'), 'utf8');
// The fragment `assets.rs` composes ahead of the tail inside the same IIFE
// (`compose_webmcp_module`): `buildRequest` and `toolOptions`. The tail calls
// `toolOptions` for every `tools.json` entry, so a harness without it could
// only ever be given an empty manifest.
const core = fs.readFileSync(
  path.join(here, '..', '..', '..', '..', 'ui', 'assets', 'webmcp-core.js'),
  'utf8'
);

// The page's own tools, as the `page_tools` of a sandbox that offers
// everything names them (`Offer::page_tools`, pinned with the rest of that
// document in `tests/snapshots/dev.tools.json`).
const PAGE_TOOLS = [{ name: 'dev_compile_block' }, { name: 'dev_export' }];

// Builds one fresh, isolated instance of the tail's closure. Each instance
// gets its own stub `document`/`window`/`fetch` so tests can't leak state
// (in particular `outstanding`/`polling`) into one another.
/**
 * @param {object} [options]
 * @param {boolean} [options.hasModelContext]  give the stub navigator a WebMCP
 *   registrar, as a browser that supports it would.
 * @param {{navigator?: object, document?: object}} [options.registries]  put
 *   these WebMCP registries where a browser would — `navigator.modelContext`,
 *   `document.modelContext` — instead of `hasModelContext`'s recording one
 *   (`ui/assets/test/registries.mjs` has the shapes). A test reads each
 *   registry's own `tools` then; the harness's `tools` map stays empty.
 * @param {(name: string) => boolean} [options.refuseTool]  which names that
 *   registrar refuses: `registerTool` throws for them, as Chrome does for a
 *   duplicate name or a schema it will not take. None, by default.
 * @param {object|null} [options.compilerManifest]  what
 *   `/__impresspress_dev/compiler/manifest.json` answers with: an object for a
 *   bundle that shipped the browser toolchain, `null` for one that did not
 *   (the host 404s, which is a normal build — see `discoverCompiler`).
 * @param {Promise<void>|null} [options.manifestGate]  when set, the manifest
 *   request parks on this promise. On the real page the file listing and the
 *   manifest race, and without a gate the manifest always wins here — so this
 *   is the only way to see the page learn about a block BEFORE it learns it
 *   has a compiler.
 * @param {Array<{path: string, sha256: string, content: string,
 *                encoding?: string, size?: number, damaged?: boolean}>}
 *   [options.workspace]  the files `/b/dev/api/files` lists and
 *   `/b/dev/api/files/read` answers with. `encoding` defaults to `utf8`;
 *   `base64` is how the real endpoint reports a file that is not text, which
 *   is the case `snapshotBlock` has to refuse. A `damaged` one is listed, and
 *   its read is refused as the real endpoint refuses it (`files.rs`).
 * @param {Function|null} [options.compiler]  what the tail's
 *   `new BrowserRustCompiler(manifest, { guest })` builds. In the shipped page this
 *   binding comes from the module import `assets.rs` emits ahead of the IIFE
 *   (`DEV_JS_IMPORTS`); the harness reads the TAIL, which has no import, so it
 *   is supplied here instead. `null` for a sandbox that compiles no blocks,
 *   whose script is composed without that import: the name does not exist.
 * @param {object|(() => {status?: number, body: object})} [options.guest]
 *   what `GET /b/dev/api/guest` answers with — a `GuestResponse`
 *   (`contracts.rs`). The default is a well-formed one at version 1, so a
 *   test that is not about the guest never has to build one. A function, for
 *   a test whose subject is a failed fetch: called once per request, it
 *   returns the status (200 when omitted) and the body to answer with.
 * @param {(request: object) => object | Promise<object>} [options.stage]  what
 *   `POST /b/dev/api/builds/stage` answers with, given the decoded request
 *   body — a `StageBuildResponse` (`contracts.rs`), or a promise of one.
 * @param {object|null} [options.exportManifest]  what
 *   `/b/dev/api/export/manifest` answers with — an `ExportManifest`
 *   (`contracts.rs`), or `null` for a 400 (nothing published yet).
 * @param {{status?: number, body?: string, bytes?: number}} [options.exportZip]
 *   what `/b/dev/api/export` answers with. The body is opaque to the page —
 *   it only ever calls `.blob()` on it — so a short string stands in for the
 *   archive.
 * @param {{pages: string[], stays: string[], look_at: string[]}|(() => object)} [options.exportForm]
 *   what `/b/dev/api/export/form` answers with — an `ExportForm`
 *   (`contracts.rs`). Only a sandbox of pages asks.
 * @param {{status: number, body: object}|null} [options.exportRefusal]  when
 *   set, BOTH export endpoints answer with this instead — a refusal that is
 *   about the site rather than about either request (`export.rs`'s `Refusal`
 *   is raised before the two handlers diverge).
 * @param {Promise<void>|null} [options.exportGate]  when set, the archive
 *   request parks on this promise, so a test can observe the page WHILE an
 *   export is in flight.
 * @param {(asked: {question: string, label: string, tone: string}) => boolean} [options.confirm]
 *   the human's answer to what Delete asks through the page's shared confirm
 *   dialog (`window.impresspressConfirm`, which chrome.js provides on the real
 *   page), given what it asked. Throws when not given.
 * @param {() => string|null} [options.prompt]  the human's answer to New
 *   file's `window.prompt()`. Throws when not given.
 * @param {object|(() => object)} [options.status]  what `/b/dev/api/status`
 *   answers with — a `StatusResponse`. A function, for a test whose subject
 *   is what the page does when the answer CHANGES: the page polls it, and
 *   every mutating call ends with one more read of it.
 * @param {{tools?: object[], page_tools?: object[]}|null} [options.toolsManifest]
 *   what `/b/dev/api/tools.json` answers with. `null` — the default — is a
 *   manifest with no tools in it, which is what every test that is not about
 *   the manifest's tools wants. Unless a test says otherwise it names both of
 *   the page's own tools (`PAGE_TOOLS`), as a sandbox that offers everything
 *   does.
 * @param {{generation(): number, count(): number}|null} [options.siteRegistrar]
 *   what `webmcp.js` publishes as `window.__impresspressWebmcp` — the other
 *   registrar on the real page, whose tools sit beside this page's. `null`,
 *   the default, is a page on which that script has not run yet. A test
 *   changes what the object answers and fires `impresspress:webmcp-loaded`
 *   (`fireWindow`) the way the script does when a load settles.
 * @param {number|null} [options.toolsFailure]  when set, `tools.json` is
 *   refused with this status instead of answered.
 * @param {(url: string, init: object|undefined) => ({status?: number,
 *   body: object}|undefined)} [options.endpoint]  the answer to a request no
 *   other option covers — the endpoints a `tools.json` tool invokes. Return
 *   `undefined` to decline.
 * @param {Promise<void>|null} [options.statusGate]  when set, every status
 *   request parks on this promise, so a test can fire more poll ticks WHILE
 *   one is still outstanding — the only way to see the poll's in-flight
 *   guard, since nothing else in this harness yields.
 * @param {string[]} [options.absent]  the ids the document does not have. A
 *   sandbox of pages is served without the compiler's pane and the ladder
 *   (`page.rs`'s `pages_body`).
 * @param {string} [options.hash]  what the page's address ends with.
 */
/** A Node timer that does not hold the process open. */
const unref = (timer) => {
  if (timer && typeof timer.unref === 'function') {
    timer.unref();
  }
  return timer;
};

export function instantiate({
  hasModelContext = false,
  registries = null,
  refuseTool = () => false,
  compilerManifest = null,
  manifestGate = null,
  workspace = [],
  compiler = class {
    constructor() {
      throw new Error('this harness instance was not given a compiler');
    }
  },
  guest = {
    version: 1,
    files: {
      'Cargo.toml': '[package]\nname = "wafer_guest"\n',
      'src/lib.rs': 'pub const WAFER_GUEST_VERSION: u32 = 1;\n'
    },
    warmup: {
      crate_name: 'hello',
      files: { 'Cargo.toml': '[package]\nname = "hello"\n', 'src/lib.rs': '' }
    }
  },
  // A refusal rather than a throw or a success: an instance that was never
  // given a staging endpoint must not be able to look like one that staged
  // something, and the code says which instance it was.
  stage = () => ({
    build_id: null,
    success: false,
    diagnostics: [
      {
        severity: 'error',
        code: 'harness',
        message: 'this harness instance was not given a staging endpoint',
        file: null,
        line: null,
        column: null
      }
    ],
    generation: null,
    progress: []
  }),
  // An idle sandbox with nothing live, which is what every test that does not
  // care about the status wants: no `activation`, no `active_generation`.
  status = {},
  toolsManifest = null,
  siteRegistrar = null,
  toolsFailure = null,
  endpoint = () => undefined,
  statusGate = null,
  // Only a sandbox of pages has the notice of an ended session, and the
  // question about the contact form in a download.
  absent = ['dev-signed-out', 'dev-form-choice'],
  hash = '',
  exportManifest = null,
  exportZip = { status: 200, body: 'PK\u0003\u0004zip' },
  exportGate = null,
  exportRefusal = null,
  exportForm = { pages: [], stays: [], look_at: [] },
  // The human's answers to Delete's confirm dialog and New file's `prompt()`.
  // Throwing by default: a test that reaches a dialog it did not answer is
  // testing something it did not mean to.
  confirm = () => {
    throw new Error('this harness instance was not given an answer to the confirm dialog');
  },
  prompt = () => {
    throw new Error('this harness instance was not given an answer to prompt()');
  }
} = {}) {
  // Everything `exportSite` handed the browser: one entry per download it
  // started, with the anchor's `download` name and the object URL it built.
  // The tail deliberately reaches `window`/`document` for the download rather
  // than returning bytes (there is nothing else a page CAN do with a file),
  // so this is the only way to assert that it did.
  const downloads = [];
  // Every `window.alert()`: what the human was told about their own click.
  const alerts = [];
  const revoked = [];
  const fetchCalls = [];
  // Every `setInterval` the tail has running, by id, so `fireInterval` can
  // deliver a tick and a cleared interval stops receiving them.
  const liveIntervals = new Map();
  // Every `window.addEventListener` the tail makes, so a test can fire the
  // real handler — `pagehide`'s `event.persisted` branch is a decision the
  // handler owns, and there is no other way to reach it.
  const windowListeners = [];
  // `navigator.serviceWorker`, as far as the tail uses it: the target the
  // worker's `postMessage`s arrive on. A real `EventTarget`, so a test
  // delivers a push the way a browser does — `dispatchEvent(new
  // MessageEvent('message', { data }))` — and the tail's own listener, with
  // its own filtering, is what handles it.
  const serviceWorker = new EventTarget();
  // Enough of an element for the tail to build a list out of: the tail's only
  // DOM verbs are `innerHTML = ''` to empty a container and `appendChild` to
  // refill it, so `children` plus an `innerHTML` setter that clears it is a
  // faithful model of both — and it is what lets a test read the options the
  // Compile select was actually given, rather than trusting that a function
  // that appended into a black hole did the right thing.
  //
  // `textContent` follows the DOM: reading it concatenates the children's
  // text, and writing it replaces the children. `createTextNode` and
  // `removeChild` are the log's verbs (it appends one line at a time), so a
  // test can tell an append from a rewrite.
  const fakeElement = () => {
    let ownText = '';
    const element = {
      value: '',
      className: '',
      disabled: false,
      title: '',
      scrollTop: 0,
      scrollHeight: 0,
      children: [],
      attributes: {},
      setAttribute(name, value) {
        this.attributes[name] = value;
      },
      getAttribute(name) {
        return name in this.attributes ? this.attributes[name] : null;
      },
      appendChild(child) {
        this.children.push(child);
        return child;
      },
      removeChild(child) {
        const index = this.children.indexOf(child);
        if (index === -1) {
          throw new Error('removeChild: not a child of this element');
        }
        this.children.splice(index, 1);
        return child;
      },
      get childNodes() {
        return this.children;
      },
      get firstChild() {
        return this.children[0] ?? null;
      },
      get textContent() {
        return ownText + this.children.map((child) => child.textContent ?? '').join('');
      },
      set textContent(value) {
        ownText = String(value);
        this.children.length = 0;
      },
      checked: false,
      focused: false,
      focus() {
        this.focused = true;
      },
      listeners: {},
      addEventListener(type, listener) {
        this.listeners[type] = listener;
      },
      // How far the page above it was when the page was scrolled to it.
      scrolledTo: [],
      scrollIntoView() {
        this.scrolledTo.push(elements.get('dev-file-list').children.length);
      }
    };
    Object.defineProperty(element, 'innerHTML', {
      enumerable: true,
      configurable: true,
      get: () => '',
      set: (value) => {
        if (value === '') {
          element.children.length = 0;
        }
      }
    });
    return element;
  };

  // The attributes `blocks/dev/page.rs` actually ships on an element, for the
  // ids where the INITIAL state is load-bearing rather than incidental.
  // `#dev-compile` is `disabled` in the markup and only the compiler manifest
  // may clear it, so a stub that started it enabled would let a
  // `discoverCompiler` that did nothing at all pass.
  const MARKUP = {
    'dev-console-run': { disabled: true },
    'dev-editor-text': { disabled: true },
    'dev-save': { disabled: true },
    'dev-compile': { disabled: true },
    'dev-export': { disabled: true },
    'dev-form-choice': { hidden: true }
  };

  // Memoised by id, unlike `createElement`: the tail looks an element up once
  // and keeps it, so a stub that handed out a fresh object per call would let
  // a test read an element the code under test never touched. The map is
  // returned so a test can assert on what the tail did to the document.
  const elements = new Map();
  const elementById = (id) => {
    if (absent.includes(id)) {
      return null;
    }
    if (!elements.has(id)) {
      elements.set(id, Object.assign(fakeElement(), MARKUP[id]));
    }
    return elements.get(id);
  };

  // Everything the stub `navigator.modelContext` was handed, by name. The
  // shipped file registers `dev_compile_block` and `dev_export` itself
  // (`registerPageLocal`), and their `execute` is the only way to reach the
  // tool's own error handling — the split between a compiler failure, which
  // is a RESULT, and a machinery failure, which is an `isError`.
  const tools = new Map();

  /** One JSON body, as `api.get`/`api.post` read it (`response.text()`). */
  const answer = (body, status = 200) =>
    Promise.resolve({ ok: status < 400, status, text: async () => JSON.stringify(body) });

  const entry = (file) => ({
    path: file.path,
    sha256: file.sha256,
    size: file.size ?? file.content.length
  });

  // What the stub navigator offers as `navigator.modelContext`: the given
  // registry, or — with `hasModelContext` — one that records into `tools`.
  const navigatorRegistry = registries
    ? registries.navigator
    : hasModelContext
      ? {
          registerTool(options) {
            if (refuseTool(options.name)) {
              throw new Error(`the browser refused ${options.name}`);
            }
            tools.set(options.name, options);
          },
          unregisterTool(name) {
            tools.delete(name);
          }
        }
      : undefined;

  const sandbox = {
    document: {
      getElementById: elementById,
      // An anchor the tail can set `href`/`download` on, append, click and
      // remove. `click()` records the download instead of starting one.
      createTextNode(text) {
        return { nodeType: 3, textContent: String(text) };
      },
      createElement(tag) {
        const element = fakeElement();
        if (tag === 'a') {
          element.click = () => downloads.push({ href: element.href, name: element.download });
          element.remove = () => {};
        }
        return element;
      },
      body: { appendChild: (child) => child },
      addEventListener() {},
      ...(registries && registries.document ? { modelContext: registries.document } : {})
    },
    window: {
      location: { hash },
      addEventListener(type, listener) {
        windowListeners.push({ type, listener });
      },
      ...(siteRegistrar ? { __impresspressWebmcp: siteRegistrar } : {}),
      // chrome.js's promise-returning confirm, answered by the test.
      impresspressConfirm: async (asked) => confirm(asked),
      alert: (message) => alerts.push(message),
      prompt
    },
    navigator: {
      serviceWorker,
      ...(navigatorRegistry ? { modelContext: navigatorRegistry } : {})
    },
    fetch(...args) {
      fetchCalls.push(args);
      // The tail makes two kinds of request on load and they cannot share one
      // canned answer, so the stub routes by URL — the same split the real
      // page has: `api.*` calls go to the block's JSON API and read
      // `response.text()`, while the compiler manifest is a STATIC file read
      // with `response.json()` whose absence (404) is a normal build.
      const url = String(args[0]);
      if (url === '/__impresspress_dev/compiler/manifest.json') {
        const response =
          compilerManifest === null
            ? { ok: false, status: 404 }
            : { ok: true, status: 200, json: async () => compilerManifest };
        return manifestGate ? manifestGate.then(() => response) : Promise.resolve(response);
      }
      // The two file endpoints, answered from `workspace` — enough of the
      // real `files.rs` for `loadFiles` and `snapshotBlock` to run against:
      // the list filters on `?prefix=`, and the read is by exact path and
      // reports the file's own encoding.
      if (url === '/b/dev/api/files' || url.startsWith('/b/dev/api/files?')) {
        // `URLSearchParams` percent-decodes, which is what the runtime does
        // too (`wafer-block`'s `http_codec` runs the raw query through
        // `form_urlencoded::parse` before a block ever sees it) — so the
        // `blocks%2Fhello%2F` the tail sends arrives here as `blocks/hello/`,
        // exactly as it does on the server.
        const prefix = url.includes('?')
          ? (new URLSearchParams(url.slice(url.indexOf('?') + 1)).get('prefix') ?? '')
          : '';
        return answer({ files: workspace.filter((f) => f.path.startsWith(prefix)).map(entry) });
      }
      if (url === '/b/dev/api/files/read') {
        const { path: wanted } = JSON.parse(args[1].body);
        const file = workspace.find((f) => f.path === wanted);
        if (!file) {
          return answer({ error: 'not_found', message: `no file at ${wanted}` }, 404);
        }
        if (file.damaged) {
          const message = `the stored content of ${wanted} is damaged. Write the file again, or delete it.`;
          return answer({ error: 'DataLoss', message }, 500);
        }
        // `FileReadResponse`'s own five fields.
        return answer({
          path: file.path,
          sha256: file.sha256,
          size: file.size ?? file.content.length,
          encoding: file.encoding ?? 'utf8',
          content: file.content
        });
      }
      if (url === '/b/dev/api/guest') {
        if (typeof guest === 'function') {
          const { status: code = 200, body } = guest();
          return answer(body, code);
        }
        return answer(guest);
      }
      if (url === '/b/dev/api/builds/stage') {
        // Through a promise, so a `stage` that is itself async — one that
        // takes time, the way activation does — is awaited like the real
        // request rather than answered with a pending promise as its body.
        return Promise.resolve(stage(JSON.parse(args[1].body))).then((body) => answer(body));
      }
      if (url === '/b/dev/api/status') {
        const body = () => (typeof status === 'function' ? status() : status);
        // Read at RESOLUTION, not at call time, for the same reason
        // `exportGate` exists: a parked request that had already snapshotted
        // its answer could not show a test what changed while it was parked.
        return statusGate ? statusGate.then(() => answer(body())) : answer(body());
      }
      if (exportRefusal !== null && url.startsWith('/b/dev/api/export')) {
        return answer(exportRefusal.body, exportRefusal.status);
      }
      if (url === '/b/dev/api/export/form') {
        return answer(typeof exportForm === 'function' ? exportForm() : exportForm);
      }
      if (url === '/b/dev/api/export/manifest') {
        // `null` is the 400 the endpoint answers on an instance that has
        // published nothing — the one refusal `exportSite` can meet before it
        // has asked for a single byte of archive.
        return exportManifest === null
          ? answer({ error: 'failed_precondition', message: 'there is nothing to export yet' }, 400)
          : answer(exportManifest);
      }
      if (url === '/b/dev/api/export') {
        const { status: code = 200, body = '' } = exportZip;
        // `exportGate`, when given, holds the archive request open so a test
        // can observe what the page looks like WHILE an export is running —
        // the only way to see the in-flight guard, since nothing else in this
        // harness yields.
        if (exportGate) {
          return exportGate.then(() => ({
            ok: code < 400,
            status: code,
            text: async () => body,
            blob: async () => ({ size: body.length, type: 'application/zip' })
          }));
        }
        return Promise.resolve({
          ok: code < 400,
          status: code,
          text: async () => body,
          // The page only ever calls `.blob()` on this response, and only
          // ever hands the result to `URL.createObjectURL` — so an object
          // carrying the size is a faithful stand-in for a Blob here.
          blob: async () => ({ size: body.length, type: 'application/zip' })
        });
      }
      if (url === '/b/dev/api/tools.json') {
        // A body with no `tools` array is a manifest with nothing to
        // register but the page's own, which is what every test that is not
        // about registration wants.
        if (toolsFailure !== null) {
          return answer({ error: 'internal', message: 'no manifest' }, toolsFailure);
        }
        return answer({ page_tools: PAGE_TOOLS, ...toolsManifest });
      }
      const custom = endpoint(url, args[1]);
      if (custom !== undefined) {
        return answer(custom.body, custom.status ?? 200);
      }
      return answer({ error: 'not_found', message: `the harness has no answer for ${url}` }, 404);
    },
    // The tail's own name for the class `assets.rs` imports into the module.
    ...(compiler === null ? {} : { BrowserRustCompiler: compiler }),
    // The real `URL` — the preview's stylesheet swap resolves `href`s with
    // it — plus the download half of `exportSite`. A counter rather than a
    // real object URL: the page's only contract with it is "what
    // `createObjectURL` returned is what `revokeObjectURL` is later given".
    URL: class extends URL {
      static createObjectURL(blob) {
        return `blob:fake/${blob.size}`;
      }
      static revokeObjectURL(url) {
        revoked.push(url);
      }
    },
    // Both timer functions are UNREF'd. Node keeps the process alive while a
    // timer is pending, and the tail schedules two long ones on purpose: the
    // ~300 ms status poll while a mutating call is in flight, and
    // `exportSite`'s 60 s object-URL revoke. A test that triggered either
    // would otherwise sit there until it fired. `unref` changes nothing about
    // when the callback runs — only whether Node waits for it.
    setTimeout: (fn, ms) => unref(globalThis.setTimeout(fn, ms)),
    clearTimeout: globalThis.clearTimeout,
    AbortController,
    console,
    Promise,
    // Registered as well as scheduled: the poll interval is 300 ms and a test
    // about what two ticks do to each other must not have to wait 600 ms for
    // them. `fireInterval` below runs the callbacks of every interval that is
    // still live, which is what a tick IS.
    setInterval: (fn, ms) => {
      const id = unref(globalThis.setInterval(fn, ms));
      liveIntervals.set(id, fn);
      return id;
    },
    clearInterval: (id) => {
      liveIntervals.delete(id);
      clearInterval(id);
    },
    Date,
    Array,
    Math,
    Error,
    JSON
  };

  // `vm` would be the conventional tool here, but the tail's top level
  // already runs long enough (`loadFiles().catch(...)`, event listener
  // registration) that a plain `Function` constructor closing over the
  // stub globals above is simpler than wiring a full `vm.Context`, and
  // nothing in the tail needs real module semantics.
  const factory = new Function(
    ...Object.keys(sandbox),
    `${core}
${tail}
return {
  log,
  LOG_LIMIT,
  withProgress,
  get outstanding() { return outstanding },
  get isPolling() { return polling !== null },
  abort,
  registerPageTool,
  unregisterPageTools,
  get registered() { return webmcp.names() },
  isFileConflict,
  refusalBody,
  refusalMessage,
  describeCompiler,
  snapshotBlock,
  renderBlockChoices,
  compileBlock,
  exportSite,
  downloadSite,
  updateExportButton,
  get exportInFlight() { return exportInFlight },
  get statusInFlight() { return statusInFlight },
  get compilerManifest() { return compilerManifest },
  refreshAfterChange,
  openFile,
  save,
  remove,
  create,
  get pageTools() { return pageTools.slice() },
  get hasWebmcp() { return hasWebmcp },
  exampleArguments,
  showConsoleTool,
  renderConsole,
  runConsoleTool
};`
  );
  const handle = factory(...Object.values(sandbox));
  // Fires every `window` listener the tail registered for `type`, with
  // `event` as the argument — the shape a browser would deliver.
  const fireWindow = (type, event) => {
    windowListeners
      .filter((l) => l.type === type)
      .forEach((l) => l.listener(event));
  };
  // Deliver one tick to every interval the tail currently has running.
  const fireInterval = () => {
    for (const fn of [...liveIntervals.values()]) {
      fn();
    }
  };
  // Deliver one message from the service worker, as a browser would.
  const push = (data) => serviceWorker.dispatchEvent(new MessageEvent('message', { data }));
  return {
    handle,
    document: sandbox.document,
    fetchCalls,
    fireWindow,
    fireInterval,
    push,
    elements,
    tools,
    downloads,
    alerts,
    revoked
  };
}
