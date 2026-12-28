// Harness for the behaviour tests of the RENDERED service worker
// (`sw_runtime_stopped.test.mjs`, `sw_runtime_kept.test.mjs`,
// `sw_sandbox_mode.test.mjs`).
//
// Run through `cargo test -p impresspress-bundle` — the test in
// `tests/bundle_integration.rs` that runs each file renders the shipped
// `sw.js.tmpl` with the real bundler and passes each rendering's path in an
// environment variable (`SW_JS` is always the default one). Loading the rendered file
// rather than the template is the point: what is under test is what a browser
// is served, placeholders substituted.
//
// One substitution is made here, and only one. The worker's first statement
// imports the wasm-bindgen glue from an absolute URL (`/app-<hash>.js`), which
// nothing in Node can resolve; that line is replaced with the four bindings
// it would have produced, taken from the stubs a test passes in. Everything
// below it runs as shipped, against a stub `self` and a stub `fetch`.
import fs from 'node:fs';
import path from 'node:path';

// The stubs stand in for the runtime's glue, so nothing here can see a glue
// that lacks one of these exports — the failure a browser reports at module
// link time, before any of `sw.js` runs. That is checked on real bundles
// instead: `scripts/check-bundle-runtime.mjs` links a built `sw.js` against
// its real glue, in CI's `E2E build` job (impresspress-web, and
// `examples/minimal-browser`, a cdylib that is not impresspress-web) and its
// dev-sandbox job (the workspace and its export shell).
const GLUE_IMPORT =
  /^import init, \{ compiled_sandbox_mode, initialize, handle_request \} from '[^']+';$/m;

function source(variable) {
  const file = process.env[variable];
  if (!file) {
    throw new Error(
      `${variable} is not set: these tests load a rendered sw.js, which ` +
        '`cargo test -p impresspress-bundle` renders and passes in'
    );
  }
  const rendered = fs.readFileSync(file, 'utf8');
  if (!GLUE_IMPORT.test(rendered)) {
    throw new Error('the rendered sw.js no longer imports the wasm glue the way this harness replaces');
  }
  return rendered.replace(
    GLUE_IMPORT,
    'const { init, compiled_sandbox_mode, initialize, handle_request } = globalThis.__swRuntimeStubs;'
  );
}

// Each rendering, read the first time a worker asks for it, so a test file
// needs only the variables it uses. `SW_JS` is the default rendering;
// `sw_sandbox_mode.test.mjs` adds one per sandbox mode, one for
// a workspace that offers pages only and one
// for a workspace built with an export shell.
const SOURCES = new Map();
function rendering(variable) {
  if (!SOURCES.has(variable)) SOURCES.set(variable, source(variable));
  return SOURCES.get(variable);
}

/// The URL a rendered worker has for one of the binaries it keeps
/// (`RUNTIME_URL`, `ENGINE_URL`): the bundler's hashed `.wasm` name.
function binaryUrl(rendered, name) {
  const declared = rendered.match(new RegExp(`^const ${name} = '([^']+)';$`, 'm'));
  if (!declared) throw new Error(`the rendered sw.js no longer declares ${name}`);
  return declared[1];
}
/// Those of the default rendering: the runtime binary, and the database engine
/// kept beside it.
export const RUNTIME_URL = binaryUrl(rendering('SW_JS'), 'RUNTIME_URL');
export const ENGINE_URL = binaryUrl(rendering('SW_JS'), 'ENGINE_URL');
/// The Cache Storage cache the worker keeps them in.
export const RUNTIME_CACHE = '__impresspress_runtime';
/// The bytes of a binary, as the bundler left it beside the rendered `sw.js`.
const bytesOf = (variable, url) => new Uint8Array(fs.readFileSync(path.join(path.dirname(process.env[variable]), url)));
/// What the harness's host serves at the two URLs.
export const RUNTIME_BYTES = bytesOf('SW_JS', RUNTIME_URL);
export const ENGINE_BYTES = bytesOf('SW_JS', ENGINE_URL);

export const ORIGIN = 'https://app.example';
/// The address of the page the harness's one client is on: a path only the
/// runtime serves.
export const CLIENT_URL = `${ORIGIN}/b/auth/login`;
/// What the static host serves at the boot shell's URL.
export const SHELL_HTML = '<!DOCTYPE html><title>the boot shell</title>';
/// What the static host serves at `/` when the shell is elsewhere: a landing
/// page of the app's own that loads no loader (as an app that lists `/` in
/// `extra_bypass_exact` and sets `shell_path` keeps there).
export const LANDING_HTML = '<!DOCTYPE html><title>a landing page</title>';

/// The boot shell's URL path a rendering was built with: its `const
/// SHELL_URL`, rendered from `[app] shell_path` as a JSON string.
function shellUrlOf(rendered) {
  const declared = rendered.match(/^const SHELL_URL = ("[^"]*");$/m);
  if (!declared) throw new Error('the rendered sw.js no longer declares SHELL_URL');
  return JSON.parse(declared[1]);
}

let instances = 0;

/// The sandbox mode a rendering was built for: its `const SANDBOX`.
function sandboxOf(rendered) {
  const declared = rendered.match(/^const SANDBOX = '([^']*)';$/m);
  if (!declared) throw new Error('the rendered sw.js no longer declares SANDBOX');
  return declared[1];
}

/// One fresh worker: its own module instance (so its own `poisoned` state),
/// its own stubs. `runtime` supplies `init` / `compiled_sandbox_mode` /
/// `initialize` / `handle_request`; each defaults to succeeding —
/// `compiled_sandbox_mode` to answering the mode the rendering was built
/// for, as a runtime from the same build does; `runtime.compiledSandboxMode`
/// is another answer, a runtime from another build. `runtime.host(url)` is the static host's
/// answer to a request the worker makes; by default it has the boot shell at
/// the rendering's shell path (`/` but where `shell_path` says otherwise,
/// and then LANDING_HTML at `/`), the binaries at RUNTIME_URL and ENGINE_URL,
/// and nothing else — a plain file server, with no fallback for the paths only
/// the runtime serves. `variable` names another
/// rendering by the environment variable it was passed in.
///
/// The worker starts as an INSTALLED one: its two binaries are already
/// kept in Cache Storage, as `install` left them — unless `runtime.kept` is
/// `false`, a worker whose kept binaries have gone. `runtime.erasePending` is a
/// promise: an erase another tab holds ERASE_LOCK for until it settles.
/// `runtime.superseded` gives the registration a newer version waiting. `runtime.quotaFull` makes
/// every put into the runtime cache fail as a full quota does,
/// `runtime.putFails` as a broken cache. `runtime.engineSizeUnknown` is a worker
/// whose bundler did not have the engine's file.
export async function loadWorker(runtime = {}, { variable } = {}) {
  let source = rendering(variable ?? 'SW_JS');
  if (runtime.engineSizeUnknown) source = source.replace(/^(const BINARY_BYTES = .*: )\d+ };$/m, '$10 };');
  const shellUrl = shellUrlOf(source);
  const binaries = new Map(
    ['RUNTIME_URL', 'ENGINE_URL'].map((name) => {
      const url = binaryUrl(source, name);
      return [url, bytesOf(variable ?? 'SW_JS', url)];
    })
  );
  const listeners = {};
  const network = [];
  // The options each of those requests was made with, in the same order.
  const networkInits = [];
  const posted = [];
  const navigated = [];
  const warnings = [];
  let unregistered = 0;
  let claimed = 0;
  // The Web Locks held now, and those held when `initialize()` was called.
  const heldLocks = new Set();
  const queues = new Map();
  let eraseOver = false;
  if (runtime.erasePending) runtime.erasePending.then(() => (eraseOver = true));
  const initializeHeld = [];
  // Lock requests and `initialize()` calls, in order.
  const timeline = [];

  // What `init()` was handed, each time it was called.
  const inits = [];
  // Each time the worker asked the runtime which sandbox mode it was
  // compiled as: how many `init()` calls had been made by then.
  const modeChecks = [];
  const client = {
    url: CLIENT_URL,
    postMessage: (message) => posted.push(message),
    // Resolves or rejects as `runtime.navigate` says: a real `navigate()`
    // rejects for a client the worker does not control.
    navigate: (url) => {
      navigated.push(url);
      return runtime.navigate ? runtime.navigate(url) : Promise.resolve(client);
    }
  };
  // Cache Storage, as far as the worker uses it: each cache a map from the
  // absolute URL of a key to what was put there — its body as text, its
  // status and headers — handed back as a fresh `Response` by `match`.
  const stores = new Map();
  const keyOf = (key) => new URL(typeof key === 'string' ? key : key.url, ORIGIN).href;
  const store = (name) => {
    if (!stores.has(name)) stores.set(name, new Map());
    return stores.get(name);
  };
  globalThis.caches = {
    delete: async (name) => stores.delete(name),
    open: async (name) => {
      const entries = store(name);
      return {
        put: async (key, response) => {
          if (runtime.putFails && name === RUNTIME_CACHE) throw new DOMException('No.', 'UnknownError');
          if (runtime.quotaFull && name === RUNTIME_CACHE) {
            throw new DOMException('The quota has been exceeded.', 'QuotaExceededError');
          }
          entries.set(keyOf(key), {
            body: new Uint8Array(await response.arrayBuffer()),
            status: response.status,
            headers: [...response.headers]
          });
        },
        match: async (key) => {
          const entry = entries.get(keyOf(key));
          return entry && new Response(entry.body, { status: entry.status, headers: entry.headers });
        },
        keys: async () => [...entries.keys()].map((url) => ({ url })),
        delete: async (key) => entries.delete(keyOf(key))
      };
    }
  };
  if (runtime.kept !== false) {
    for (const [url, body] of binaries) {
      store(RUNTIME_CACHE).set(keyOf(url), {
        body,
        status: 200,
        headers: [['content-type', 'application/wasm']]
      });
    }
  }

  delete globalThis.__impresspressDatabaseEngine;
  globalThis.__swRuntimeStubs = {
    init: async (options) => {
      inits.push(options);
      if (runtime.init) return runtime.init(options);
    },
    compiled_sandbox_mode: () => {
      modeChecks.push(inits.length);
      return runtime.compiledSandboxMode ?? sandboxOf(source);
    },
    initialize: async (options) => {
      timeline.push('initialize');
      initializeHeld.push([...heldLocks]);
      if (runtime.initialize) return runtime.initialize(options);
    },
    handle_request:
      runtime.handle_request ??
      (async () => ({ response: new Response('from the runtime'), after: Promise.resolve() }))
  };
  globalThis.self = {
    location: { origin: ORIGIN, href: `${ORIGIN}/sw.js` },
    addEventListener: (type, listener) => {
      listeners[type] = listener;
    },
    skipWaiting: async () => {},
    // Web Locks, as a worker has them: one worker, so a lock is always free;
    // what a test reads is which were held when.
    navigator: {
      locks: {
        // Exclusive, as Web Locks are: a request waits for the holder
        // before it, in the order the requests were made.
        request: async (name, options, callback) => {
          const act = typeof options === 'function' ? options : callback;
          if (typeof options === 'object' && options.ifAvailable) {
            timeline.push(`look ${name}`);
            // Held by an erase another tab is in the middle of.
            if (runtime.erasePending && !eraseOver) return act(null);
            return act({ name });
          }
          timeline.push(`lock ${name}`);
          const before = queues.get(name) ?? Promise.resolve();
          let done;
          queues.set(name, new Promise((resolve) => (done = resolve)));
          await before;
          // An erase another tab is in the middle of: the lock is granted
          // once it is over.
          if (runtime.erasePending) {
            await runtime.erasePending;
            eraseOver = true;
          }
          heldLocks.add(name);
          try {
            return await act();
          } finally {
            heldLocks.delete(name);
            done();
          }
        }
      }
    },
    registration: {
      // A newer version coming in over this worker (`runtime.superseded`).
      installing: null,
      waiting: runtime.superseded ? { state: 'installed' } : null,
      unregister: async () => {
        unregistered += 1;
        if (typeof runtime.unregisters === 'function') return runtime.unregisters();
        return runtime.unregisters ?? true;
      }
    },
    clients: {
      claim: async () => {
        claimed += 1;
      },
      matchAll: async () => [client]
    }
  };
  // What the static host would say. `network` records what it was asked for:
  // the URL string the worker passed, or the request object it forwarded;
  // `networkInits`, the options it passed with it.
  globalThis.fetch = async (request, init) => {
    network.push(request);
    networkInits.push(init);
    if (runtime.host) return runtime.host(request);
    if (request === shellUrl) {
      return new Response(SHELL_HTML, { status: 200, headers: { 'Content-Type': 'text/html' } });
    }
    if (request === '/') {
      return new Response(LANDING_HTML, { status: 200, headers: { 'Content-Type': 'text/html' } });
    }
    if (binaries.has(request)) {
      return new Response(binaries.get(request), { status: 200, headers: { 'Content-Type': 'application/wasm' } });
    }
    return new Response('no such file', { status: 404 });
  };

  // A distinct URL per call, so each call evaluates the module afresh.
  instances += 1;
  const url = `data:text/javascript;base64,${Buffer.from(`${source}\n// ${instances}`).toString('base64')}`;
  await import(url);

  /// Dispatch a fetch event and resolve to what the worker answered with —
  /// `undefined` if it never called `respondWith` (a bypassed request).
  ///
  /// The request is a plain object, not a `Request`: `mode: 'navigate'` is the
  /// property under test and the constructor refuses it.
  async function request(pathname, { method = 'GET', mode = 'cors' } = {}) {
    let answer;
    const event = {
      request: { url: `${ORIGIN}${pathname}`, method, mode },
      respondWith: (promise) => {
        answer = promise;
      },
      waitUntil: () => {}
    };
    listeners.fetch(event);
    return { response: await answer, sent: event.request };
  }

  /// A page posting `data` to the worker; resolves once whatever the worker
  /// asked to be kept alive for has finished.
  async function message(data, ports = []) {
    const kept = [];
    listeners.message({ data, ports, waitUntil: (promise) => kept.push(promise) });
    await Promise.all(kept);
  }

  /// Dispatch a lifecycle event (`install`, `activate`) and resolve once
  /// what the worker asked to be kept alive for has settled — rejecting as
  /// it did, which for `install` is the browser discarding the version.
  async function lifecycle(type) {
    const kept = [];
    listeners[type]({ waitUntil: (promise) => kept.push(promise) });
    await Promise.all(kept);
  }

  return {
    /// The boot shell's URL path this rendering was built with.
    shellUrl,
    request,
    message,
    lifecycle,
    /// The locks held at each call of `initialize()`.
    initializeHeld,
    timeline,
    /// Request a Web Lock as another party on the origin would.
    requestLock: (name, act) => self.navigator.locks.request(name, act),

    /// What `init()` was handed on each call.
    inits,
    /// Each `compiled_sandbox_mode()` call, as the number of `init()` calls
    /// made before it.
    modeChecks,
    /// The entry kept for `url` in the runtime cache: its bytes and headers.
    keptEntry: (url) => store(RUNTIME_CACHE).get(keyOf(url)),
    /// The URLs kept in the runtime cache, as paths.
    runtimesKept: () => [...store(RUNTIME_CACHE).keys()].map((url) => new URL(url).pathname),
    /// How many times the worker claimed its clients.
    claimed: () => claimed,
    network,
    networkInits,
    posted,
    navigated,
    /// What the worker left for the boot shell, or `undefined`.
    leftForBootShell: () => {
      const entry = store('__impresspress_sw_stopped').get(keyOf('/__impresspress_sw_stopped'));
      return entry && JSON.parse(new TextDecoder().decode(entry.body));
    },
    /// How many times the worker unregistered itself. It never should: a
    /// dead worker stays registered so that it can answer navigations.
    unregistered: () => unregistered
  };
}

/// Silence the worker's own `console.log` / `console.error` for one test and
/// hand back what it said at error level.
export function captureConsole(t) {
  const errors = [];
  t.mock.method(console, 'log', () => {});
  t.mock.method(console, 'warn', () => {});
  t.mock.method(console, 'error', (...args) => errors.push(args.map(String).join(' ')));
  return errors;
}
