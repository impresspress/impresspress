// Harness for the behaviour tests of the RENDERED boot loader
// (`loader_recovery.test.mjs`, `loader_preflight.test.mjs`). The counterpart
// of `harness.mjs`, and run the same way: the tests in
// `tests/bundle_integration.rs` that name the two files render the shipped
// `loader.js.tmpl` with the real bundler and pass the path in `LOADER_JS`.
//
// `loader.js` is a classic script whose last statement is `boot();`. One
// substitution is made: that statement becomes `return boot();`, so a test can
// await the boot it started. Everything above it runs as shipped, as the body
// of a function whose parameters are the browser globals it reaches for.
import fs from 'node:fs';

function source(variable) {
  const file = process.env[variable];
  if (!file) {
    throw new Error(
      `${variable} is not set: these tests load a rendered loader.js, which ` +
        '`cargo test -p impresspress-bundle` renders and passes in'
    );
  }
  const rendered = fs.readFileSync(file, 'utf8');
  if (!/\nboot\(\);\n$/.test(rendered)) {
    throw new Error('the rendered loader.js no longer ends in the `boot();` this harness replaces');
  }
  return rendered.replace(/\nboot\(\);\n$/, '\nreturn boot();\n');
}

const SOURCE = source('LOADER_JS');
// The rendering with a shell path of its own (`[app] shell_path`), read the
// first time a test asks for it — see `NON_ROOT_SHELL`.
let nonRootShellSource;
function nonRootShell() {
  nonRootShellSource ??= source('LOADER_JS_SHELL');
  return nonRootShellSource;
}
let shellIsBootSource;
function shellIsBoot() {
  shellIsBootSource ??= source('LOADER_JS_SHELL_IS_BOOT');
  return shellIsBootSource;
}

/// The rendering in `LOADER_JS_SHELL`: built with `shell_path = "/chat"` and
/// `boot_redirect = "/b/home"`, as an app that keeps another document at `/`
/// (a landing page) and serves its boot shell at `/chat` is. `loadShell`'s
/// `nonRootShell` picks it.
export const NON_ROOT_SHELL = { path: '/chat', bootUrl: '/b/home' };

/// The rendering in `LOADER_JS_SHELL_IS_BOOT`: `shell_path = "/chat"` and
/// `boot_redirect = "/chat"` with `/` on the bypass list — gizza.ai's own
/// shape, where the app is opened where the shell stands. `loadShell`'s
/// `shellIsBoot` picks it.
export const SHELL_IS_BOOT = { path: '/chat' };

/// The timers the loader sets, by the constant each is set with, read from the
/// rendered source: the stub below tells them apart by their delay, so it
/// keys every one to the constant that names it rather than to a number
/// written here. Refused, so that a change cannot slip past the stub:
/// - two of these constants with the same value (the stub could not tell
///   their timers apart);
/// - a `setTimeout` whose delay is a number written in place, other than the
///   `0` that leaves the current task (it would be stubbed as whichever timer
///   shares its value).
function timerDelays(rendered) {
  const value = (name) => {
    const match = rendered.match(new RegExp(`\\nconst ${name} = ([\\d_]+);`));
    if (!match) throw new Error(`the rendered loader.js no longer declares ${name}`);
    return Number(match[1].replaceAll('_', ''));
  };
  const delays = {
    control: value('CONTROL_WAIT_MS'),
    install: value('INSTALL_WAIT_MS'),
    eraseLock: value('ERASE_WAIT_MS'),
    runtimeAnswer: value('RUNTIME_ANSWER_MS'),
    deadline: value('BOOT_PROBE_TIMEOUT_MS'),
    retry: value('PROBE_RETRY_MS'),
    browserAnswer: value('BROWSER_ANSWER_MS'),
    httpsAnswer: value('HTTPS_ANSWER_MS'),
    slowDownload: value('SLOW_DOWNLOAD_MS'),
    activateAsk: value('ACTIVATE_ASK_MS')
  };
  if (new Set(Object.values(delays)).size !== Object.keys(delays).length) {
    throw new Error(`two of the loader's timer constants share a value: ${JSON.stringify(delays)}`);
  }
  for (const delay of setTimeoutDelays(rendered)) {
    if (/^\d[\d_]*$/.test(delay) && delay !== '0') {
      throw new Error(`a timer in loader.js has a delay written in place: ${delay} ms`);
    }
  }
  return delays;
}

/// The delay argument of every `setTimeout(…)` call in `source`, as written:
/// the text after the call's last top-level comma.
function setTimeoutDelays(source) {
  const delays = [];
  for (let at = source.indexOf('setTimeout('); at !== -1; at = source.indexOf('setTimeout(', at + 1)) {
    let depth = 0;
    let lastComma = -1;
    for (let i = at + 'setTimeout'.length; i < source.length; i += 1) {
      const c = source[i];
      if (c === '(' || c === '[' || c === '{') depth += 1;
      else if (c === ')' || c === ']' || c === '}') {
        depth -= 1;
        if (depth === 0) {
          delays.push(source.slice(lastComma + 1, i).trim());
          break;
        }
      } else if (c === ',' && depth === 1) lastComma = i;
    }
  }
  return delays;
}

const DELAYS = timerDelays(SOURCE);

export const ORIGIN = 'https://app.example';
export const STOP_CACHE = '__impresspress_sw_stopped';
export const STOP_KEY = '/__impresspress_sw_stopped';
export const BREAKER = '__impresspress_sw_recover';
export const RECOVERY_DONE = '__impresspress_recovery_done';
export const RECOVERY_LOCK = '__impresspress_recovery';
export const ERASE_LOCK = '__impresspress_erase';
export const RECOVERED_CACHE = '__impresspress_recovered';
export const RECOVERED_KEY = '/__impresspress_recovered';
/// The cache the worker keeps its runtime binary in (`RUNTIME_CACHE` in
/// sw.js and loader.js): the app's own, which a recovery drops.
export const RUNTIME_CACHE = '__impresspress_runtime';
/// Caches that are not the app's: the ones the page engines' libraries keep
/// downloaded model weights in — WebLLM's (`webllm-engine.js`) and
/// transformers.js's (`embed-engine.js`, `t2i-engine.js`): hundreds of MB to
/// several GB in a real browser. Nothing of impresspress's ever erases them.
export const MODEL_CACHES = ['webllm/model', 'webllm/config', 'webllm/wasm', 'transformers-cache'];
/// Every cache a shell starts with, unless a test seeds more.
export const SEEDED_CACHES = [RUNTIME_CACHE, ...MODEL_CACHES];
/// The runtime binary the registered worker was built for — the version a
/// death in these tests is a death of — and the one a newer version an update
/// brings in was built for. Each worker answers its own when asked
/// (`impresspress-runtime`).
export const OLD_RUNTIME = '/app_bg-aaaaaaaa.wasm';
export const NEW_RUNTIME = '/app_bg-bbbbbbbb.wasm';

/// A worker answering the shell's `impresspress-runtime` question.
function answerRuntime(message, ports, runtime) {
  if (message.type === 'impresspress-runtime') ports[0].postMessage({ runtime });
}

function storage(initial = {}, cleared = () => {}) {
  const map = new Map(Object.entries(initial));
  // Every value a key was set to, in order: a recovery and the probe that
  // ends it happen on one load now, so what a flag WAS is read here.
  const writes = [];
  return {
    writes,
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => {
      writes.push([k, String(v)]);
      map.set(k, String(v));
    },
    removeItem: (k) => map.delete(k),
    clear: () => {
      cleared();
      map.clear();
    },
    map
  };
}

/// A stub element: enough for `textContent`, `disabled`, and a click.
function element() {
  const listeners = {};
  return {
    textContent: '',
    disabled: false,
    addEventListener: (type, listener) => {
      listeners[type] = listener;
    },
    click: () => listeners.click()
  };
}

/// One page load of the boot shell.
///
/// - `session`   — sessionStorage as the previous load left it
/// - `stop`      — the body sw.js left in Cache Storage (any JSON value), or
///                 `undefined` for no entry
/// - `probe`     — `fetch`'s answer to the boot probe: a `Response`, or a
///                 function returning one / throwing. A throw is a request
///                 the browser would not make or finish: WebKit rejects every
///                 request a document makes once a navigation away from it
///                 has begun, the request under way included
/// - `nonRootShell` — the rendering whose shell is not at `/`
///                 (`NON_ROOT_SHELL`)
/// - `shellIsBoot` — the rendering whose shell is not at `/` and is its boot
///                 URL too (`SHELL_IS_BOOT`)
/// - `now`       — what `Date.now()` returns
/// - `path`      — the path the shell was loaded at; `/` is its own, anything
///                 else is a shell sw.js answered a dead-runtime navigation
///                 with
/// - `search`    — the query string the shell was loaded with (the boot URL
///                 is `/`, so any makes this load a redirect, not a reload)
/// - `title`     — what the page's `[data-app-title]` element shows, or `null`
///                 for a page without one; `documentTitle` is `<title>`
/// - `timesOut`  — how many asks in a row never get an answer (`true`: all
///                 of them). An ask (`askApp`) is one 60 s timer over one or
///                 more probes; the timer of an ask that is to run out fires
///                 at once, and its first probe's `fetch` rejects as an
///                 aborted request does. Asks are counted by the probes made
///                 before each: the Nth ask with no probe made again in
///                 between is the Nth probe (no test combines the two)
/// - `controlled` — what controls the page: `true`, the registered worker;
///                 `false`, nothing; `'dead'`, a worker that is not the
///                 registered one (a dead one another tab unregistered)
/// - `claims`    — whether the registered worker takes the page when asked
///                 to; `false` is a worker that never does, and the wait for
///                 it runs out at once
/// - `recovered` — the deaths already recorded as recovered from on this
///                 origin: `[{ id, at }]`
/// - `locks`     — whether the browser has Web Locks
/// - `registeredUrl` — the script URL of the worker the origin already has
///                 registered, if it has one; or `{ installing, waiting,
///                 active }`, a script URL for each version there is
/// - `installs`  — whether a newly registered worker installs; `false` is one
///                 the browser discards (its state is `redundant`), and
///                 `'after one'` a host whose first answer is such a one
/// - `eraseLockTaken` — whether another tab holds the erase lock, for longer
///                 than this one waits for it; `giveEraseLock` lets it go.
///                 `'refused'` is a browser that gives none
/// - `eraseFails` — OPFS entries that cannot be removed
/// - `opfsFiles` — the OPFS entries there are
/// - `onProbe`   — called when the probe is made, with `post` (sw.js posting a
///                 message to this page) and `leave` (a navigation away from
///                 this page beginning — a link, the address bar, an agent's
///                 `goto`), before the probe is answered
/// - `registerFails` — `navigator.serviceWorker.register` rejects with this
/// - `hostSilent` — the calls the host never answers: `'register'`, `'replace'`
///                 (a `register()` of a replacement only) and `'update'`. The
///                 page's wait for each runs out in the next turn, or, after
///                 `holdWaits`, when the test says so (`waitsOver`);
///                 `answerLate` settles them afterwards
/// - `update`    — what the registration's update check finds: `'installs'`,
///                 a newer version that installs and then activates (taking
///                 the page); `'fails'`, one the browser discards while
///                 installing; `'active'`, a newer version that had already
///                 activated before this page asked — and, where the page
///                 is `controlled`, already took it; nothing, by default
/// - `answersRuntime` — whether the registered (older) worker answers the
///                 shell's question about its version; `false` is a worker
///                 from before the question existed, and the wait for its
///                 answer runs out at once
/// - `installs: 'stalls'` — a newly registered worker that installs and then
///                 never activates (as Chromium has been seen to leave one);
///                 the wait for it runs out at once. Where the origin has a
///                 registration (`registeredUrl`), each version registered
///                 over it is a new one, left `waiting` there in its place.
///                 `'stalls-installing'`: the same, but each version is left
///                 `installing` — its install never finishes. `'late'`: one
///                 that activates a moment after that wait has run out
/// - `secure`    — whether the page is a secure context (`window
///                 .isSecureContext`); `false` is the same shell served over
///                 plain http at a LAN address
/// - `serviceWorkers` — whether the browser has `navigator.serviceWorker`;
///                 `false` is the one built into another app on an iPhone
/// - `moduleWorkers` — whether a service worker can be a module, as `sw.js`
///                 is; `false` is Firefox before 147, whose `register()` does
///                 not read the `type` it is given, runs the file as a classic
///                 script and refuses it; `'refused'` is Chrome before 91,
///                 whose `register()` reads it and refuses a module, whatever
///                 the address
/// - `noAddress` — what `register()` does with an address that is none, which
///                 is how the page asks about modules: `'refuses'` it;
///                 `'forbids'` it with a `SecurityError`, as a window may that
///                 allows no service worker, and its text speaks of the
///                 module; `'hangs'`, never answering;
///                 `'takes'` it, and the origin has a registration more
/// - `directory` — what `navigator.storage.getDirectory()` does:
///                 `'resolves'`; `'refuses'`, as in a private window of
///                 Firefox or where site data is blocked; `'fails'`, as on a
///                 disk that fails and in a private window of Safari;
///                 `'hangs'`, never answering; `'missing'`, a browser without
///                 the call; and `'no storage'`, one without
///                 `navigator.storage`
/// - `writable`  — whether a file can be written (`createWritable` on
///                 `FileSystemFileHandle`); `false` is Safari before 26, and
///                 `'no handle'` a browser without `FileSystemFileHandle`
///                 (Safari before 15.2 has none of the three; here each is
///                 missing alone, so a test sees which one was asked for)
export function loadShell({
  session = {},
  stop,
  probe,
  nonRootShell: atNonRootShell = false,
  shellIsBoot: atShellIsBoot = false,
  now = 1_000_000,
  path = '/',
  search = '',
  timesOut = false,
  onProbe,
  registerFails,
  controlled = true,
  claims = true,
  recovered,
  locks = true,
  eraseFails = [],
  registeredUrl,
  hostSilent = [],
  installs = true,
  eraseLockTaken = false,
  update,
  answersRuntime = true,
  opfsFiles = ['app.sqlite'],
  title = 'Kiln & Co',
  documentTitle = title,
  secure = true,
  serviceWorkers = true,
  moduleWorkers = true,
  noAddress = 'refuses',
  directory = 'resolves',
  writable = true
} = {}) {
  // The calls the host has not answered (`hostSilent`).
  const unanswered = [];
  const noAnswer = () =>
    new Promise((resolve, reject) => unanswered.push({ resolve, reject }));
  // A newly registered version that never activates, either way.
  const stalls = installs === 'stalls' || installs === 'stalls-installing';
  // Registrations, erasures and clearings, in the order they happened.
  const events = [];
  const sessionStorage = storage(session, () => events.push('clear sessionStorage'));
  const localStorage = storage({ theme: 'dark' }, () => events.push('clear localStorage'));
  // `#status`, keeping every line written to it.
  const statusLines = [];
  const status = {
    ...element(),
    get textContent() {
      return statusLines.length ? statusLines[statusLines.length - 1] : 'Loading...';
    },
    set textContent(text) {
      statusLines.push(text);
    }
  };
  // The card's elements, new ones each time it is drawn.
  const ui = new Map();
  let markup = '';
  const card = {
    classList: { add: () => {} },
    // What it held as the page was loaded is no markup here.
    childNodes: [],
    replaceChildren() {
      this.innerHTML = '';
    },
    get innerHTML() {
      return markup;
    },
    set innerHTML(html) {
      markup = html;
      ui.clear();
    }
  };
  const document = {
    getElementById: (id) => {
      if (id === 'status') return status;
      // The stuck UI's elements exist once its markup has been written.
      if (!card.innerHTML.includes(`id="${id}"`)) return null;
      if (!ui.has(id)) ui.set(id, element());
      return ui.get(id);
    },
    // `index.html` shows the title inside the card, so it is there until the
    // stuck UI replaces the card's content. `title: null` is a page with no
    // such element (a deployment's own boot page).
    querySelector: (selector) => {
      if (selector === '.loader') return card;
      if (selector === '[data-app-title]' && title !== null && card.innerHTML === '') {
        return { textContent: title };
      }
      return null;
    },
    title: documentTitle,
    body: card
  };

  // Cache Storage: cache name → (key → JSON body).
  const cacheStore = new Map(SEEDED_CACHES.map((name) => [name, new Map([['/', {}]])]));
  if (stop !== undefined) cacheStore.set(STOP_CACHE, new Map([[STOP_KEY, stop]]));
  if (recovered !== undefined) {
    cacheStore.set(RECOVERED_CACHE, new Map([[RECOVERED_KEY, { deaths: recovered }]]));
  }
  const caches = {
    has: async (name) => cacheStore.has(name),
    keys: async () => [...cacheStore.keys()],
    delete: async (name) => cacheStore.delete(name),
    open: async (name) => {
      if (!cacheStore.has(name)) cacheStore.set(name, new Map());
      const cache = cacheStore.get(name);
      return {
        match: async (key) =>
          cache.has(key) ? new Response(JSON.stringify(cache.get(key))) : undefined,
        put: async (key, response) => {
          cache.set(key, await response.json());
        }
      };
    }
  };

  const location = {
    href: `${ORIGIN}${path}${search}`,
    origin: ORIGIN,
    pathname: path,
    reloads: 0,
    replaced: [],
    reload() {
      this.reloads += 1;
    },
    replace(url) {
      this.replaced.push(url);
    }
  };
  // The page's own listeners, by event type: `leave` fires `beforeunload`
  // on them, which is what a browser does the moment a navigation away from
  // this document begins.
  const windowListeners = [];
  const window = {
    location,
    isSecureContext: secure,
    addEventListener: (type, listener) => windowListeners.push({ type, listener })
  };
  const leave = () =>
    windowListeners.filter((l) => l.type === 'beforeunload').forEach((l) => l.listener({}));
  // This document coming back from the back/forward cache.
  const comeBack = () =>
    windowListeners
      .filter((l) => l.type === 'pageshow')
      .forEach((l) => l.listener({ persisted: true }));

  const messageListeners = [];
  let registered = 0;
  let unregistered = 0;
  const controlListeners = [];
  const registeredUrls = [];
  // What `register()` was called with: the addresses, whether the browser went
  // on to register them or refused, and what was no address at all.
  const registerCalls = [];
  const notAddresses = [];
  const asked = [];
  const workerListeners = new Set();
  const worker = {
    state:
      stalls || installs === 'late' ? 'installed' : installs ? 'activated' : 'redundant',
    addEventListener: (type, l) => type === 'statechange' && workerListeners.add(l),
    removeEventListener: (type, l) => workerListeners.delete(l),
    // The page asking the worker to take it.
    postMessage: (message, ports) => {
      if (answersRuntime) answerRuntime(message, ports, OLD_RUNTIME);
      asked.push(message);
      if (!claims || message.type !== 'impresspress-claim') return;
      queueMicrotask(() => {
        controller = worker;
        controlListeners.forEach((l) => l({}));
      });
    }
  };
  let controller = null;
  let registration = null;
  // What this load registered, where the origin had nothing.
  let made;
  let updates = 0;
  // A version of the registration other than the stub `worker`: it keeps
  // its own state, tells its listeners when that changes, and takes the page
  // when asked to.
  const version = (state) => {
    const listeners = new Set();
    const next = {
      state,
      fire: () => [...listeners].forEach((l) => l({})),
      scriptURL: `${ORIGIN}/sw.js`,
      addEventListener: (type, l) => type === 'statechange' && listeners.add(l),
      removeEventListener: (type, l) => listeners.delete(l),
      postMessage: (message, ports) => {
        answerRuntime(message, ports, NEW_RUNTIME);
        asked.push(message);
        if (message.type !== 'impresspress-claim') return;
        queueMicrotask(() => {
          controller = next;
          controlListeners.forEach((l) => l({}));
        });
      }
    };
    return next;
  };
  // The newer version already in place (`update: 'active'`), and the page
  // it took, if any.
  const already = update === 'active' ? version('activated') : null;
  // The newer version an update check finds (`update`): `installing` at
  // first, then — a turn later — installed and activated, taking the page;
  // or discarded.
  const incoming = () => {
    const next = version('installing');
    const fire = next.fire;
    setTimeout(() => {
      events.push(update === 'installs' ? 'update installed' : 'update discarded');
      registration.installing = null;
      if (update !== 'installs') {
        next.state = 'redundant';
        fire();
        return;
      }
      next.state = 'installed';
      registration.waiting = next;
      fire();
      setTimeout(() => {
        registration.waiting = null;
        registration.active = next;
        next.state = 'activated';
        fire();
      }, 1);
    }, 1);
    return next;
  };
  if (controlled === true) controller = already ?? worker;
  if (controlled === 'dead') controller = { state: 'activated', scriptURL: `${ORIGIN}/sw.js` };
  const serviceWorker = {
    get controller() {
      return controller;
    },
    addEventListener: (type, listener) => {
      if (type === 'message') messageListeners.push(listener);
      if (type === 'controllerchange') controlListeners.push(listener);
    },
    register: async (url, options = {}) => {
      // In a browser's order: the options it knows are read, then the
      // address, and only then does anything happen.
      const type = moduleWorkers ? options.type : undefined;
      const isAddress = URL.canParse(url, ORIGIN);
      (isAddress ? registerCalls : notAddresses).push(url);
      if (moduleWorkers === 'refused' && type === 'module') {
        throw new DOMException(
          "type 'module' in RegistrationOptions is not implemented yet.",
          'NotSupportedError'
        );
      }
      if (!isAddress) {
        if (noAddress === 'forbids') {
          throw new DOMException('This window runs no module.', 'SecurityError');
        }
        if (noAddress === 'hangs') await new Promise(() => {});
        if (noAddress === 'takes') {
          events.push(`register ${url}`);
          return {
            unregister: async () => {
              events.push(`unregister ${url}`);
              return true;
            }
          };
        }
        throw new TypeError(`ServiceWorkerContainer.register: ${url} is not a valid URL.`);
      }
      if (type !== 'module') {
        throw new TypeError(
          `ServiceWorker script at ${new URL(url, ORIGIN).href} for scope ${ORIGIN}/ ` +
            'threw an exception during script evaluation.'
        );
      }
      registeredHolding.push([...held]);
      const replaces = url.includes('?recovery=');
      if (hostSilent.includes('register') || (replaces && hostSilent.includes('replace'))) {
        return noAnswer();
      }
      if (registerFails) throw registerFails;
      registered += 1;
      registeredUrls.push(url);
      events.push(`register ${url}`);
      if (installs === 'after one') worker.state = registered === 1 ? 'redundant' : 'activated';
      if (stalls && registeredUrl !== undefined) {
        const current = await serviceWorker.getRegistration();
        const installing = installs === 'stalls-installing';
        const stalled = version(installing ? 'installing' : 'installed');
        stalled.scriptURL = new URL(url, ORIGIN).href;
        current.installing = installing ? stalled : null;
        current.waiting = installing ? null : stalled;
        return current;
      }
      if (installs === 'late') {
        // Activates a moment after the wait for it has already run out.
        setTimeout(() => {
          events.push('activated late');
          worker.state = 'activated';
          [...workerListeners].forEach((l) => l({}));
        }, 20);
      }
      made = {
        active: worker,
        update: async () => {
          if (hostSilent.includes('update')) return noAnswer();
        }
      };
      return made;
    },
    // The registration the origin already has, if any: `registeredUrl` is
    // its worker's script URL. Its active worker is the one that controls
    // the page, unless `update` is `'active'`.
    getRegistration: async () => {
      if (registeredUrl === undefined) return made;
      if (registration) return registration;
      const urls = typeof registeredUrl === 'string' ? { active: registeredUrl } : registeredUrl;
      registration = Object.fromEntries(
        Object.entries(urls).map(([slot, scriptURL]) => [
          slot,
          slot === 'active' && update === 'active'
            ? already
            : slot === 'active' && controlled === true
              ? Object.assign(worker, { scriptURL })
              : {
                  scriptURL,
                  addEventListener: () => {},
                  removeEventListener: () => {},
                  postMessage: (message, ports) => {
                    if (answersRuntime) answerRuntime(message, ports, OLD_RUNTIME);
                  }
                }
        ])
      );
      registration.installing ??= null;
      registration.waiting ??= null;
      registration.update = async () => {
        updates += 1;
        if (hostSilent.includes('update')) return noAnswer();
        if (update === 'installs' || update === 'fails') registration.installing = incoming();
      };
      return registration;
    },
    getRegistrations: async () => [
      {
        unregister: async () => {
          unregistered += 1;
          return true;
        }
      }
    ]
  };
  const opfs = new Set(opfsFiles);
  const lockRequests = [];
  // The locks held at each OPFS removal, and at each registration.
  const erasedHolding = [];
  const registeredHolding = [];
  // How many registrations had been made each time the storage was asked for.
  const storageAsked = [];
  // What the two that reject give, as Firefox and as WebKit word it.
  const directoryErrors = {
    refuses: ['Security error when calling GetDirectory', 'SecurityError'],
    fails: [
      'The operation failed for an unknown transient reason (e.g. out of memory).',
      'UnknownError'
    ]
  };
  const storageManager = {
    estimate: async () => ({ usage: 0, quota: 1 }),
    ...(directory !== 'missing' && {
      getDirectory: async () => {
        storageAsked.push(registered);
        if (directory in directoryErrors) throw new DOMException(...directoryErrors[directory]);
        if (directory === 'hangs') await new Promise(() => {});
        return {
          entries: async function* () {
            for (const name of [...opfs]) yield [name, {}];
          },
          getFileHandle: async (name) => {
            events.push(`create ${name}`);
            if (eraseFails.includes(name)) throw new DOMException('no room', 'QuotaExceededError');
            opfs.add(name);
            return {};
          },
          removeEntry: async (name) => {
            events.push(`erase ${name}`);
            erasedHolding.push([...held]);
            if (eraseFails.includes(name)) {
              throw new DOMException('the file is in use', 'NoModificationAllowedError');
            }
            opfs.delete(name);
          }
        };
      }
    })
  };
  const navigator = {
    ...(serviceWorkers && { serviceWorker }),
    ...(directory !== 'no storage' && { storage: storageManager })
  };
  class FileHandle {}
  if (writable === true) FileHandle.prototype.createWritable = async () => {};
  // The Web Locks this tab holds now, by name.
  const held = new Set();
  // Each request, with the locks held when it was made.
  const asking = [];
  let takenElsewhere = eraseLockTaken;
  let giveEraseLock = () => {};
  if (locks) {
    // One tab, so a lock is always free: what a test reads is that the
    // work was done holding it. The recovery lock's requests are recorded
    // with the state they were made in.
    navigator.locks = {
      request: async (name, ...rest) => {
        const act = rest.pop();
        const [{ signal } = {}] = rest;
        asking.push({ name, holding: [...held] });
        if (name === ERASE_LOCK && takenElsewhere === 'refused') {
          throw new DOMException('no locks here', 'SecurityError');
        }
        if (name === ERASE_LOCK && takenElsewhere) {
          if (signal?.aborted) throw new DOMException('The request was aborted.', 'AbortError');
          await new Promise((given, refused) => {
            giveEraseLock = given;
            signal?.addEventListener('abort', () => refused(new DOMException('The request was aborted.', 'AbortError')));
          });
        }
        // One that is just being let go is free a moment later.
        if (held.has(name)) await new Promise((resolve) => setImmediate(resolve));
        if (held.has(name)) throw new Error(`the lock ${name} was requested while held`);
        if (name === RECOVERY_LOCK) {
          lockRequests.push({ name, registrations: registered, unregistered, opfs: [...opfs] });
        }
        held.add(name);
        try {
          return await act({ name });
        } finally {
          held.delete(name);
        }
      }
    };
  }

  const post = (data) => messageListeners.forEach((l) => l({ data }));
  // Whether the probe with this index (0 for the first) runs out of time.
  const probeTimesOut = (index) => timesOut === true || index < Number(timesOut);
  const probes = [];
  const fetch = async (url, init) => {
    const outOfTime = probeTimesOut(probes.length);
    probes.push({ url, init });
    if (onProbe) onProbe({ post, leave });
    if (outOfTime) {
      if (!init.signal.aborted) throw new Error('the probe timer did not abort the request');
      throw new DOMException('The operation was aborted.', 'AbortError');
    }
    const answer = typeof probe === 'function' ? await probe() : probe;
    return answer ?? new Response('<html>', { status: 200 });
  };

  // `reload()` after a good probe is deferred with `setTimeout(…, 0)`; run it
  // at once so a test sees it without waiting.
  // An ask's 60 s abort timer is set just before its first `fetch`, so the
  // ask it belongs to is the one that makes the next probe: fired at once
  // for an ask that is to run out of time (`timesOut`), real otherwise — but
  // never holding the process open.
  // The 10 s waits run out in the next turn, after every answer the browser
  // does give: for a worker that never claims or never activates, and for a
  // host that does not answer (`hostSilent`).
  //
  // In a browser that hangs, the 3 s it has for an answer run out in the next
  // turn: after every answer it does give.
  //
  // The pause before a probe that could not be made is asked again runs in
  // the next turn: a probe that keeps failing is asked again and again, as
  // in a browser, and a test ends that by running the deadline out
  // (`deadline`).
  //
  // A 60 s timer that is not fired at once is kept, so a test can run it out
  // when it chooses (`deadline`); `clearTimeout` forgets it.
  const deadlines = [];
  // The same for the wait for the erase lock (`eraseWait`).
  const eraseWaits = [];
  // The sentence about a slow download, until it is called off.
  const slowDownloads = [];
  // The waits for the host, once a test holds them (`holdWaits`).
  let heldWaits = null;
  const keep = (fn, ms, kept) => {
    const handle = setTimeout(fn, ms).unref();
    kept.push({ handle, fn, ms });
    return handle;
  };
  const setTimeoutStub = (fn, ms) => {
    if (ms === DELAYS.retry) return setTimeout(fn, 0);
    if (ms === DELAYS.browserAnswer && [directory, noAddress].includes('hangs')) {
      return setTimeout(fn, 0);
    }
    if ((ms === DELAYS.control || ms === DELAYS.install) && heldWaits) return keep(fn, ms, heldWaits);
    if (ms === DELAYS.install && hostSilent.length > 0) return setTimeout(fn, 0);
    if (ms === DELAYS.control && (!claims || stalls || installs === 'late' || hostSilent.length > 0)) {
      return setTimeout(fn, 0);
    }
    let now;
    if (ms === 0) now = true;
    else if (ms === DELAYS.control || ms === DELAYS.install) now = false;
    else if (ms === DELAYS.eraseLock) return keep(fn, ms, eraseWaits);
    else if (ms === DELAYS.runtimeAnswer) now = !answersRuntime;
    else if (ms === DELAYS.browserAnswer) now = false;
    else if (ms === DELAYS.slowDownload) return keep(fn, ms, slowDownloads);
    else if (ms === DELAYS.deadline) now = probeTimesOut(probes.length);
    else throw new Error(`loader.js set a timer this harness does not know: ${ms} ms`);
    if (now) return (fn(), 0);
    return ms === DELAYS.deadline ? keep(fn, ms, deadlines) : setTimeout(fn, ms).unref();
  };
  const clearTimeoutStub = (handle) => {
    for (const waits of [deadlines, eraseWaits, slowDownloads]) {
      const kept = waits.findIndex((d) => d.handle === handle);
      if (kept !== -1) waits.splice(kept, 1);
    }
    clearTimeout(handle);
  };
  // What the page does every so often, until it is called off: a test says when
  // (`everySoOften`).
  const intervals = new Map();
  const setIntervalStub = (fn, ms) => {
    if (ms !== DELAYS.activateAsk) throw new Error(`loader.js set an interval this harness does not know: ${ms} ms`);
    intervals.set(intervals.size + 1, fn);
    return intervals.size;
  };
  const clearIntervalStub = (handle) => void intervals.set(handle, null);
  const DateStub = { now: () => now };
  // Every warning the loader logs, as the text of its arguments.
  const warnings = [];
  const consoleStub = {
    log() {},
    warn: (...args) => warnings.push(args.map(String).join(' ')),
    error() {}
  };

  const run = new Function(
    'window',
    'document',
    'navigator',
    'sessionStorage',
    'localStorage',
    'caches',
    'fetch',
    'setTimeout',
    'clearTimeout',
    'setInterval',
    'clearInterval',
    'Date',
    'console',
    'FileSystemFileHandle',
    atShellIsBoot
      ? shellIsBoot()
      : atNonRootShell
        ? nonRootShell()
        : SOURCE
  );
  const booted = run(
    window,
    document,
    navigator,
    sessionStorage,
    localStorage,
    caches,
    fetch,
    setTimeoutStub,
    clearTimeoutStub,
    setIntervalStub,
    clearIntervalStub,
    DateStub,
    consoleStub,
    writable === 'no handle' ? undefined : FileHandle
  );

  return {
    booted,
    status,
    /// Every line written to `#status`, in order.
    statusLines,
    /// What `sessionStorage` key `key` was set to, in order.
    written: (key) => sessionStorage.writes.filter(([k]) => k === key).map(([, v]) => v),
    location,
    session: sessionStorage,
    local: localStorage,
    probes,
    /// The stuck UI's element with this id, or `null` if it is not shown.
    stuck: (id) => document.getElementById(id),
    registered: () => registered,
    unregistered: () => unregistered,
    cacheNames: () => [...cacheStore.keys()],
    /// The dead worker leaving a cause in Cache Storage AFTER this load read
    /// its own (`takeStopCause`): another navigation of it failed.
    leaveCause: (entry) => cacheStore.set(STOP_CACHE, new Map([[STOP_KEY, entry]])),
    /// The ids of the deaths recorded as recovered from.
    recovered: () =>
      (cacheStore.get(RECOVERED_CACHE)?.get(RECOVERED_KEY)?.deaths ?? []).map((d) => d.id),
    /// Each request for the recovery lock, with the state it was made in.
    lockRequests,
    /// The locks this tab held at each OPFS removal, and at each
    /// registration (made or refused), and those it holds now.
    erasedHolding,
    registeredHolding,
    heldNow: () => [...held],
    asking,
    /// Another tab bringing in a new worker, which takes this page as well. The
    /// one there was takes no page again.
    replaceElsewhere: async () => {
      claims = false;
      controller = version('activated');
      (await serviceWorker.getRegistration()).active = controller;
    },
    /// Another tab's update coming in that the browser discards.
    failElsewhere: async () => {
      (await serviceWorker.getRegistration()).installing = incoming();
    },
    /// The other tab letting go of the erase lock (`eraseLockTaken`).
    giveEraseLock: () => {
      takenElsewhere = false;
      giveEraseLock();
    },
    /// How many times the page would still say that the download is slow.
    slowDownloads: () => slowDownloads.length,
    /// The page's intervals coming round once; answers how many there were.
    everySoOften: () => {
      const running = [...intervals.values()].filter(Boolean);
      running.forEach((fn) => fn());
      return running.length;
    },
    /// The wait for the erase lock running out; `false` when there is none.
    eraseWaitOver: () => {
      const wait = eraseWaits.pop();
      if (wait) wait.fn();
      return wait !== undefined;
    },
    /// What the page asked the registered worker.
    asked,
    /// Another tab recording, in the origin's Cache Storage, that it has
    /// recovered from the death `id`.
    recordElsewhere: async (id) => {
      const cache = await caches.open(RECOVERED_CACHE);
      await cache.put(RECOVERED_KEY, new Response(JSON.stringify({ deaths: [{ id, at: now }] })));
    },
    /// Registrations (`register <url>`), OPFS removals (`erase <name>`) and
    /// clearings (`clear localStorage`), in the order they happened.
    events,
    /// The script URLs this load registered.
    registeredUrls,
    /// The addresses `register()` was called with, registered or refused,
    /// and what it was called with that is no address.
    registerCalls,
    notAddresses,
    /// The host answering, after all, what it had left unanswered
    /// (`hostSilent`): `settle` is `'resolve'` or `'reject'`. Answers how many
    /// calls there were.
    answerLate: (settle, value) => {
      const calls = unanswered.splice(0);
      calls.forEach((call) => call[settle](value));
      return calls.length;
    },
    /// From now on the 10 s and 90 s waits run out only with `waitsOver`, which
    /// answers how long each was to be.
    holdWaits: () => {
      heldWaits = [];
    },
    waitsOver: () => {
      const over = heldWaits.splice(0);
      over.forEach(({ handle, fn }) => (clearTimeout(handle), fn()));
      return over.map(({ ms }) => ms);
    },
    /// How many update checks were asked of the existing registration.
    updates: () => updates,
    /// How many registrations this load had made each time it asked for the
    /// storage's directory.
    storageAsked,
    /// The worker that controls the page now.
    controller: () => controller,
    /// The origin's registration, once the page has asked for it.
    registration: () => registration,
    /// The record of deaths recovered from, whole.
    recoveryRecord: () => cacheStore.get(RECOVERED_CACHE)?.get(RECOVERED_KEY)?.deaths ?? [],
    opfs: () => [...opfs],
    /// sw.js posting a message to this page.
    post,
    /// Every warning the loader logged, in order.
    warnings,
    /// A navigation away from this page beginning.
    leave,
    /// This page restored from the back/forward cache.
    comeBack,
    /// The 60 s the shell gives the app to answer running out now: the
    /// pending timer fires. Throws if none is pending.
    deadline: () => {
      const pending = deadlines.pop();
      if (!pending) throw new Error('no 60 s timer is pending');
      clearTimeout(pending.handle);
      pending.fn();
    }
  };
}

/// sw.js's answer to a request for a dead runtime. `stage` is left out of the
/// body when not given, as a worker from before stages existed would; `death`
/// is the death's `id` and `runtime`.
export function stoppedResponse(cause, stage, death = {}) {
  return new Response(
    JSON.stringify({ error: 'Unavailable', message: 'x', code: 'runtime_stopped', cause, stage, ...death }),
    { status: 503, headers: { 'Content-Type': 'application/json' } }
  );
}
