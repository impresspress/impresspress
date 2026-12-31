// The `/b/dev` workspace page: registers this page's own agent tools, drives
// the file/editor/preview/progress panes over the sandbox's JSON API, and
// keeps the live-site iframe in step with what the agent publishes.
//
// Authored as a TAIL, not a script. `blocks/dev/assets.rs` composes it with
// `ui/assets/webmcp-core.js` into a single IIFE, so `webmcpRegistrar`,
// `buildRequest` and `toolOptions` are in scope here exactly as they are in
// `webmcp.js`, and nothing declared below reaches `window`. No outer IIFE and
// no `'use strict'` — the wrapper supplies both.
//
// The composed script is an ES MODULE (`<script type="module">`), because it
// imports `BrowserRustCompiler` from `/b/dev/static/compiler-adapter.js` —
// the class that drives the in-browser Rust toolchain. The import declaration
// lives in `assets.rs` (`DEV_JS_IMPORTS`), since an `import` may only stand
// at a module's top level and everything in this file is inside the wrapper's
// function body. The binding is in scope here; the Compile button is what
// will use it. Two consequences for anything written below: a module's top
// level is already strict (the wrapper's directive is now belt and braces),
// and a module has no currentScript — the `document` property that names the
// running script tag is null in one — which is why nothing here reads it.
//
// Every tool registered here is PAGE-scoped: the list comes from
// `/b/dev/api/tools.json` (the curated `dev_*` / `shop_*` allowlist), never
// from the deployment-wide manifest `webmcp.js` owns, and it is torn down
// when this page goes away. An agent on any other page of the site sees the
// site's tools and none of these.

// ---- the API client -------------------------------------------------------

// The lifetime of everything this page registers. Aborting it is the single
// teardown path: a `pagehide` the document does not come back from fires it,
// and so does the first sign that the session behind the page is gone
// (below).
var abort = new AbortController();

// A 401 means this document is still on screen but its session is not; a 403
// that its session no longer carries the admin role the tools need.
// Tearing the tools down is the honest response — an agent left holding
// tools whose every call now fails would keep retrying against a page that
// cannot answer, and the human would see no reason why.
function check(response) {
  if (response.status === 401 || response.status === 403) {
    sessionGone(response.status);
  } else if (signedOut) {
    signedOut.hidden = true;
  }
  return response;
}

// What a sandbox of pages says about it, with the way back (`page.rs`): nobody
// there was told a password. The way opens another tab, because the text in
// the editor is only in this one. A session begun there is this page's too, so
// Save works again; the tools come back with a reload.
var signedOut = document.getElementById('dev-signed-out');

function sessionGone(status) {
  if (signedOut && status === 401) {
    signedOut.hidden = false;
  }
  abort.abort();
}

// Tell the human how what they just clicked was answered. Without a session
// that is the same for every click, and the notice has the words.
function tell(words) {
  window.alert(signedOut && !signedOut.hidden ? signedOut.textContent : words);
}

var api = {
  get: function (path) {
    return fetch(path, { credentials: 'same-origin' }).then(check);
  },
  post: function (path, body) {
    return fetch(path, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body || {})
    }).then(check);
  }
};

// Parse a response the caller expects to have succeeded. Reads the body as
// text first so a failure can carry the server's own message into the log
// instead of a bare status — the sandbox's refusals (a path outside the
// workspace, a quota, a stale hash) are all things the human needs to read.
async function json(response) {
  var text = await response.text();
  if (!response.ok) {
    throw refused('', response.status, text);
  }
  return JSON.parse(text);
}

// The error of a request that was refused with `status` and `text`, which is
// what the log gets. `status` and `refusal`, the parsed answer if there is
// one, are for whoever tells a person about it.
function refused(prefix, status, text) {
  var error = new Error(prefix + 'HTTP ' + status + ': ' + text);
  error.status = status;
  error.refusal = parsedRefusal(text);
  return error;
}

// ---- the log --------------------------------------------------------------

var logEl = document.getElementById('dev-log');
var LOG_LIMIT = 200;

// One text node per line, appended. `#dev-log` is a `role="log"` live
// region, which a screen reader announces by what is ADDED to it: rewriting
// the whole text for every line would re-read the entire log each time.
// Past `LOG_LIMIT` the oldest line is removed — a removal is not announced.
function log(line) {
  // Wall-clock time-of-day: the panel's job is to let a human line up what
  // the page did with what they asked the agent for, so the absolute time
  // is more use than a relative one.
  logEl.appendChild(
    document.createTextNode(new Date().toISOString().slice(11, 19) + '  ' + line + '\n')
  );
  while (logEl.childNodes.length > LOG_LIMIT) {
    logEl.removeChild(logEl.firstChild);
  }
  logEl.scrollTop = logEl.scrollHeight;
}

function logError(error) {
  log('error: ' + (error && error.message ? error.message : String(error)));
}

// ---- progress -------------------------------------------------------------

var steps = document.getElementById('dev-progress-steps');

// The activation ladder, in `ActivationPhase`'s own order and spelling (the
// serde form is what `/b/dev/api/status` sends). `idle` — nothing in flight
// — and `failed` — it did not go live and is not all put back yet, the
// previous generation still the active one — are states of the whole
// activation rather than steps within it, so they are rendered on the list
// itself via `data-phase` and never as extra steps.
var PHASES = [
  ['validating', 'Validating'],
  ['building_runtime', 'Building runtime'],
  ['publishing', 'Publishing'],
  ['active', 'Active']
];

var lastPhase = null;
var lastDetail = null;
var lastActiveGeneration = null;

// Draw the ladder for one phase.
//
// `finished` is the difference between "the activation is HERE" and "the
// activation ENDED here": a live poll wants the phase it read marked
// `current`, while an activation that is over wants its last phase marked
// `done` like every step before it. A phase that is not a step at all
// (`idle`, `failed`) leaves every step `pending` — what happened to the
// activation as a whole is stated on the list's own `data-phase`, which is
// what the stylesheet's `[data-phase='failed']` rule reads.
//
// A sandbox of pages has no ladder: a change there is live before one could be
// read, and the log says when it was.
function drawLadder(phase, finished) {
  if (!steps) {
    return;
  }
  var reached = -1;
  PHASES.forEach(function (entry, index) {
    if (entry[0] === phase) {
      reached = index;
    }
  });

  steps.setAttribute('data-phase', phase);
  steps.innerHTML = '';
  PHASES.forEach(function (entry, index) {
    var state = 'pending';
    if (reached >= 0 && index < reached) {
      state = 'done';
    } else if (reached >= 0 && index === reached) {
      state = finished ? 'done' : 'current';
    }
    var li = document.createElement('li');
    li.className = 'dev-step';
    li.setAttribute('data-state', state);
    li.textContent = entry[1];
    steps.appendChild(li);
  });
}

// The ladder of an activation that has already FINISHED, and the generation
// it produced — or `null` when this page has not watched one finish.
//
// The journal says nothing of an activation that went live: the moment the
// swap is recorded the row rests at `idle` (`repo/runtime_state.rs`), so
// `/b/dev/api/status` stops mentioning the phases it passed through. A
// compile that took forty seconds would therefore leave a BLANK ladder at the
// next status read. Two accounts of a finished activation survive it: the
// `progress` a mutating response carries (`renderProgress`) and the service
// worker's push that the generation went live (`onGenerationActive`). Either
// records it here against the generation it published, and `renderStatus`
// keeps showing it for as long as that generation is the live one.
var completed = null;

// Draw the ladder from an activation's own after-the-fact account of itself,
// and log where the time went. `progress` is `ProgressStep[]`
// (`blocks/dev/activation.rs`) — one entry per phase, ending at `active`.
function renderProgress(generationId, progress) {
  if (!progress.length) {
    return;
  }
  completed = { generation: generationId, phase: progress[progress.length - 1].phase };
  drawLadder(completed.phase, true);
  progress.forEach(function (step) {
    log('activation: ' + step.phase + ' — ' + step.ms + ' ms' + (step.detail ? ' (' + step.detail + ')' : ''));
  });
}

function renderStatus(status) {
  var activation = status.activation;
  // A status read the worker answered while an activation was still in
  // flight can land AFTER the push that says the same activation went live:
  // the two travel on different channels, and nothing orders them. Such an
  // answer describes the past — drawing it would stand a half-finished
  // ladder, and a "live generation" line naming the previous generation,
  // over the generation this page already knows is serving.
  if (activation && completed !== null && activation.generation_id === completed.generation) {
    return;
  }
  var phase = activation ? activation.phase : 'idle';
  var activeId = status.active_generation ? status.active_generation.id : null;
  // Nothing in flight, and the generation the last activation published is
  // still the live one: keep that activation's ladder up. Blanking it would
  // be the panel forgetting the very thing it was watching a moment ago,
  // and `data-phase="active"` is not a guess — `ActivationPhase::Active`
  // means "the generation is live", which is exactly what the status just
  // confirmed. Anything else — a phase in flight, or a newer generation this
  // page did not watch land — is drawn from the status, as before.
  if (phase === 'idle' && completed !== null && completed.generation === activeId) {
    drawLadder(completed.phase, true);
  } else {
    drawLadder(phase, false);
  }

  if (phase !== lastPhase) {
    log('activation: ' + phase + (activation ? ' (' + activation.generation_id + ')' : ''));
    lastPhase = phase;
  }
  // `detail` is free text the activation may carry for exactly this panel:
  // why it failed, in phase `failed`, and empty in every other. Logged once
  // per text, not on every poll.
  if (activation && activation.detail && activation.detail !== lastDetail) {
    log(activation.detail);
    lastDetail = activation.detail;
  }
  noteLiveGeneration(activeId);
}

// Record which generation is serving, logging the change. Both the status and
// the activation push report it, so the line is written once per change
// whichever of them reports it first.
function noteLiveGeneration(activeId) {
  if (activeId !== lastActiveGeneration) {
    log('live generation: ' + (activeId || 'none'));
    lastActiveGeneration = activeId;
    if (formChoice && activeId) {
      findForm().catch(logError);
    }
  }
  // One of the two facts the Export button's state is decided from — the
  // other is whether an export is already running. `updateExportButton` is
  // the only writer of either; see it for why.
  updateExportButton();
}

var polling = null;
var lastRuntimeGeneration = null;

// How many mutating calls are outstanding. A COUNT, not a flag: two of them
// can overlap — an agent firing `shop_create_product` three times without
// awaiting each, or a human saving while a tool call runs — and a flag would
// let the first one to finish stop the interval and run the catch-up while
// the others are still in flight, blanking the panel mid-activation and
// reading a workspace that is about to change again.
var outstanding = 0;

// Whether a status request is already outstanding.
//
// The interval fires on a timer and the request is not instant, so without
// this a slow answer is met by another tick, and another. That matters
// because `/b/dev/api/status` reads the workspace manifest under
// `DevShared::workspace_manifest` (`blocks/dev/gc.rs::storage_usage`): during
// a collector pass, which holds that mutex across a loop of sequential deletes,
// every tick issued would take a place in a first-in-first-out queue and the
// user's next save would land behind all of them. With the guard the pass
// costs one waiter, whatever it takes — and a poll that is skipped loses
// nothing, since each response is a complete picture rather than a delta.
var statusInFlight = false;

// ~300 ms while a mutating call is outstanding (design §7.5), for the phases
// an activation passes through while it runs. The service worker pushes only
// the END of an activation (`onGenerationActive`); the phases in between are
// read here, and the block answers `no-store` precisely so this poll always
// sees the journal as it stands.
function startPolling() {
  if (polling !== null) {
    return;
  }
  polling = setInterval(function () {
    if (statusInFlight) {
      return;
    }
    statusInFlight = true;
    api
      .get('/b/dev/api/status')
      .then(json)
      .then(observe)
      .catch(logError)
      .then(function () {
        // A `then` after the `catch`, so the flag is cleared on a refusal as
        // well as on an answer: a guard that leaked on failure would stop the
        // panel updating for the rest of the session.
        statusInFlight = false;
      });
  }, 300);
}

function stopPolling() {
  if (polling === null) {
    return;
  }
  clearInterval(polling);
  polling = null;
}

// One status response, applied. When the runtime underneath has been rebuilt
// the deployment-wide tool set has changed with it — a compiled block brings
// its own tools, a removed one takes them away — so the site's registrations
// are refreshed. The page-scoped tools registered here are untouched by that
// refresh (`webmcp.js` only drops what `webmcp.js` itself registered).
function observe(status) {
  renderStatus(status);
  if (lastRuntimeGeneration !== null && status.runtime_generation !== lastRuntimeGeneration) {
    log('runtime rebuilt (generation ' + status.runtime_generation + ') — refreshing site tools');
    refreshSiteTools();
  }
  lastRuntimeGeneration = status.runtime_generation;
  return status;
}

// `webmcp.js` is the last script in the body (`ui/layout.rs`) while this one
// sits inside the page body, so on a `defer` load this script runs FIRST and
// `window.__impresspressWebmcp` may not exist yet. Every use is therefore
// guarded rather than assumed — and a browser without WebMCP never gets the
// object at all.
function refreshSiteTools() {
  if (window.__impresspressWebmcp) {
    return window.__impresspressWebmcp.refresh();
  }
  return Promise.resolve();
}

// Whether a mutating call that has finished owes the preview a reload the
// service worker will not push. Set by any call out of the room, spent by the
// last one — see `withProgress`.
var previewOwed = false;

// The generation a wrapped call published, or `null` when it published none.
//
// `withProgress` wraps two kinds of call, and each is read in its own shape:
// an agent tool's `execute`, whose result is a WebMCP tool result carrying
// the endpoint's response body as `structuredContent`; and this page's own
// requests — Save, Delete, New file, the compile's staging call — which
// return the response body itself. A refusal (`isError`, no
// `structuredContent`), a `blocks/` write, a data write (`shop_*`) or a throw
// published nothing.
function publishedGeneration(result) {
  if (!result) {
    return null;
  }
  var body = result.structuredContent !== undefined ? result.structuredContent : result;
  return (body && body.generation) || null;
}

// Wrap a mutating call so the panel is live for its duration and the page
// catches up with what it changed. The catch-up is in a `finally`: a refused
// write still moved the workspace's mtime nowhere, but a PARTIALLY applied
// one (a site write that published and then failed to activate) leaves the
// page showing a workspace that no longer exists.
//
// The preview follows one rule. A call that published a GENERATION is
// announced by the service worker (`onGenerationActive`), which reloads every
// tab's preview — this one included — so the catch-up leaves it alone; a
// second reload here would be the same generation twice. A call that
// published none — a `shop_*` data write above all, whose rows the framed
// site reads over `/b/products/*` — is announced by nobody, so the page
// reloads its preview for it itself.
function withProgress(execute) {
  return async function (args) {
    // Once the session is gone (`abort.signal.aborted`), the abort handler
    // has already zeroed `outstanding` and stopped the interval — this is a
    // straggler call reaching the wrapper after that (a browser that ignored
    // `registerTool`'s `signal`, or a call already queued on the event
    // loop). Joining the count back in would reopen the exact race this
    // guard exists to close, so run it plain instead of tracking it.
    if (abort.signal.aborted) {
      return execute(args);
    }
    outstanding += 1;
    startPolling();
    var result;
    try {
      result = await execute(args);
      return result;
    } finally {
      // Before the count drops, so the last call out sees every sibling's
      // debt: two overlapping calls, one a data write, still reload once.
      if (publishedGeneration(result) === null) {
        previewOwed = true;
      }
      // Clamp rather than trust the increment/decrement to stay paired: the
      // abort handler can reset `outstanding` to 0 out from under a call
      // that is still in flight (it was never given `abort.signal`, so it
      // always reaches this `finally`). Without the clamp that decrement
      // drives the count negative, `outstanding === 0` becomes unreachable,
      // and the next call would start a poll interval nothing could stop.
      outstanding = Math.max(0, outstanding - 1);
      // The LAST call out of the room turns the lights off and does the
      // catch-up once, rather than every call racing to redraw a workspace
      // its siblings are still changing. Skip it once aborted — the handler
      // already stopped polling, and the endpoints below would just refuse.
      if (outstanding === 0 && !abort.signal.aborted) {
        stopPolling();
        var reload = previewOwed;
        previewOwed = false;
        await refreshAfterChange(reload);
      }
    }
  };
}

// The file tree, and the preview only when `reloadPreviewToo` — the calls
// being caught up with published no generation, so no push is coming for
// them (`withProgress` owns that rule). No status read: a generation's
// preview reload comes from the service worker's push
// (`activation.rs::activate_staged` announces each one as it commits), and
// awaiting a status read before reloading was the delay the push removes.
async function refreshAfterChange(reloadPreviewToo) {
  try {
    if (reloadPreviewToo) {
      reloadPreview();
    }
    await loadFiles();
  } catch (error) {
    // Never let the catch-up replace the tool's own result: the agent asked
    // for a write, and whether the panel could redraw afterwards is this
    // page's problem, not the answer to that call.
    logError(error);
  }
}

// ---- the live preview -----------------------------------------------------

// The generation the preview was last (re)loaded or restyled for, or `null`
// before the first push. What makes a push idempotent: the page reacts once
// per generation, however many times it is told.
var shownGeneration = null;

// One `dev-generation` push from the service worker, whose shape
// `control.rs`'s `GenerationAnnouncement` states: generation `id` is live.
// Sent to every tab on the origin for every activation, whoever caused it —
// so this is what keeps a preview current when another tab, or an agent
// driving one, changes the site.
//
// When every changed path is a stylesheet the page's markup and scripts are
// unchanged, and swapping the stylesheets in place keeps the preview's
// scroll position and state where a reload would throw both away.
function onGenerationActive(message) {
  if (message.id === shownGeneration) {
    return;
  }
  shownGeneration = message.id;
  noteLiveGeneration(message.id);
  // The push is the end of that activation, so the ladder reads `active` —
  // and keeps reading it, through `renderStatus`, while it stays live.
  completed = { generation: message.id, phase: 'active' };
  drawLadder(completed.phase, true);

  // Only a SITE generation can be restyled in place. A compile that
  // coalesced a stylesheet write, or a rollback whose site differs only in
  // CSS, may still have changed the blocks the page calls — and those need
  // the reload whatever the paths say.
  var paths = message.changed_paths;
  var siteOnly = message.cause === 'site_write' || message.cause === 'site_delete';
  var cssOnly =
    siteOnly &&
    paths.length > 0 &&
    paths.every(function (path) {
      return /\.css$/.test(path);
    });
  if (!cssOnly || swapStylesheets(paths, message.id) === 0) {
    reloadPreview();
  }

  // Only a generation that may have changed the BLOCK set can have rebuilt
  // the runtime, and a rebuilt runtime brings a different deployment-wide
  // tool set. `observe` is what notices the new `runtime_generation` and
  // refreshes those registrations — so one status read, after the preview
  // has already been told to reload rather than before it.
  if (!siteOnly && !abort.signal.aborted) {
    api.get('/b/dev/api/status').then(json).then(observe).catch(logError);
  }
}

// Point every `<link rel="stylesheet">` in the preview whose file is one of
// `paths` at the new generation's copy, and return how many were pointed.
//
// The `?g=` query is a cache key, not a parameter: the published folder
// serves the same path with new bytes, and a link whose `href` did not change
// would not be re-fetched. Zero means the preview references none of the
// changed stylesheets directly (it `@import`s them, or is not a page at all),
// and the caller reloads instead — a swap that restyled nothing would leave
// the preview showing the previous generation.
//
// Only a same-origin link can be one of the site's files: a stylesheet from
// another origin whose pathname happens to match is someone else's file, and
// rewriting it to `pathname?g=` would point it at this origin instead.
function swapStylesheets(paths, generationId) {
  var frame = document.getElementById('dev-preview-frame');
  var swapped = 0;
  try {
    var base = frame.contentWindow.location.href;
    var origin = new URL(base).origin;
    var links = frame.contentDocument.querySelectorAll('link[rel="stylesheet"]');
    for (var i = 0; i < links.length; i += 1) {
      var url = new URL(links[i].getAttribute('href'), base);
      if (url.origin !== origin) {
        continue;
      }
      // The site is served from `/` (`page.rs`'s frame), so the workspace
      // path of `/css/site.css` is `site/css/site.css`.
      if (paths.indexOf('site' + decodeURIComponent(url.pathname)) !== -1) {
        links[i].setAttribute('href', url.pathname + '?g=' + encodeURIComponent(generationId));
        swapped += 1;
      }
    }
  } catch (error) {
    // A frame mid-navigation has no document to reach into; the reload the
    // caller falls back to is the right answer for it anyway.
    return 0;
  }
  return swapped;
}

function reloadPreview() {
  var frame = document.getElementById('dev-preview-frame');
  try {
    // The frame keeps `allow-same-origin`, so the parent may drive its
    // location directly. Reassigning `src` would work too but pushes a
    // history entry onto the frame; `reload()` replaces what it shows.
    frame.contentWindow.location.reload();
  } catch (error) {
    frame.setAttribute('src', frame.getAttribute('src'));
  }
}

// A page opened without a controlling service worker (or a test harness with
// no `navigator`) simply never hears a push; everything else on it works.
if (typeof navigator !== 'undefined' && navigator.serviceWorker) {
  navigator.serviceWorker.addEventListener('message', function (event) {
    var data = event.data;
    // Every window on the origin hears every message the worker posts
    // (`sw.js`'s self-destruct notice among them); this page acts on its own.
    if (data && data.type === 'dev-generation') {
      onGenerationActive(data);
    }
  });
}

// ---- tools ----------------------------------------------------------------

// Which tools change the site, and therefore want the progress panel live
// and the page caught up afterwards: the file tree always, and the preview
// when the call published no generation (a `shop_` data write) — a call that
// published one has its preview reloaded by the service worker's push
// instead (`withProgress` states the rule). Everything else is a read, and a
// read must NOT reload the preview: an agent listing the catalog between two
// writes would otherwise flicker the iframe and re-fetch the file tree for
// nothing.
//
// The six `dev_` names (`dev_write_file`, `dev_write_files`,
// `dev_delete_file`, `dev_create_block`, `dev_rollback`, `dev_remove_block`)
// are the mutating half of the control plane — its reads (`dev_status`,
// `dev_list_files`, `dev_read_file`, `dev_list_generations`,
// `dev_get_generation`, `dev_read_reference`) change nothing. Each is a whole
// tool name, anchored with `$`, so the batch tool is listed in its own right
// rather than matched because `dev_write_file` is a prefix of it. `shop_`
// covers the products family except its three listers (`shop_list_products`,
// `shop_list_groups`, `shop_list_offers`), which the negative lookahead
// excludes — a prefix by design, so it is the one alternative left open.
//
// `dev_compile_block` is deliberately NOT here, and it is the one absence
// that is a decision rather than an oversight. Almost all of a compile
// happens inside the worker — forty seconds in which `/b/dev/api/status`
// cannot report anything it has not already reported — so wrapping the tool
// would spend ~130 status reads and as many ladder redraws per compile, every
// one of them answering `idle`; on a D1-backed deployment those are real
// reads. `compileBlock` opens the panel around the STAGING call instead,
// which is the half the host does and the only half the journal describes,
// and the compiler's own progress reaches the log through `onProgress`.
// `dev_export` is not here either, for its own reason: it writes nothing — it
// reads the live generation and hands the browser a file — so an export must
// not reload the preview or re-fetch the file tree.
var MUTATING =
  /^(?:(?:dev_write_file|dev_write_files|dev_delete_file|dev_create_block|dev_rollback|dev_remove_block)$|shop_(?!list_))/;

// This page's hold on the browser's WebMCP registries — every one it
// provides, `navigator.modelContext` and `document.modelContext` alike
// (`webmcpRegistrar`, webmcp-core.js). Asked once: which registries exist is
// a property of the browser (and of this page being a secure context).
var webmcp = webmcpRegistrar();

// Whether this browser has WebMCP — read off `webmcp`, so everything below
// that differs by it (whether a tool is handed to a registry, what the guide
// says) agrees with where the tools actually go.
var hasWebmcp = webmcp.available;

// Every tool this page publishes, in publication order — the options objects
// themselves, `execute` and all.
//
// This is the ONE list. A WebMCP browser's agent is handed these objects
// through `webmcp.register` (each registry's `registerTool`); the Tool
// console (below) lists the same objects and calls the same `execute`. So a
// tool run from the console builds the same request, gets the same session
// check and — for a mutating tool — the same progress panel and catch-up as
// one an agent called, because it is the same function.
var pageTools = [];

// Publish one tool, whichever registrar it came from: onto `pageTools`
// always, and to every WebMCP registry the browser has. Resolves once every
// registry has answered — never rejects: a refusal is logged, and the tool
// stays in the console.
//
// The `withProgress` wrap lives HERE rather than in `registerFromManifest`
// so that both registrars obey the same rule: a page-local tool that mutates
// the site wants the panel live and the panes refreshed for exactly the
// reasons a manifest tool does, and a second copy of the decision would be a
// second place for `MUTATING` to be forgotten. Applied outermost, so the
// panel is live for the whole call — `registerFromManifest` has already
// wrapped the manifest tools' `execute` in `withSessionCheck`, which has to
// see the raw result.
//
// The argument check (`withArgumentCheck`, webmcp-core.js) goes on outside
// even that, for the same one-rule reason: Chrome does not check a call
// against `inputSchema`, and a page-local tool's `required` is as binding as
// a manifest tool's. A refused call never reaches the tool, so it opens no
// panel and starts no catch-up. A manifest tool has already been checked in
// full by `toolOptions`, which alone knows its path arguments; this repeats
// only the `required` half for it, which finds nothing new.
//
// `words`, when given, is the description in place of the tool's own.
function registerPageTool(options, words) {
  if (words) {
    options.description = words;
  }
  if (MUTATING.test(options.name)) {
    options.execute = withProgress(options.execute);
  }
  options.execute = withArgumentCheck(options.inputSchema, [], options.execute);
  // Before the WebMCP call, not after: a tool the browser's registrar
  // rejects is still a tool this page can run from the console.
  pageTools.push(options);
  // One tool a registry refused (a duplicate name, a schema it will not
  // take) is not a reason to lose the ones after it — the same per-tool
  // rule `webmcp.js` applies. With no registry there is nothing to refuse.
  return webmcp.register(options).then(function (outcome) {
    outcome.errors.forEach(logError);
  });
}

function unregisterPageTools() {
  // Runs on every `pagehide` and every 401/403, whether or not registration
  // ever happened. `clear` aborts the signal every tool was registered with
  // (how Codex's registry lets go) and unregisters each by name where the
  // registry can (how Chrome's, which ignores the signal, does); a browser
  // without WebMCP has nothing to remove.
  webmcp.clear();
}

// The session check for the manifest tools' own requests.
//
// Their `execute` comes from `toolOptions` (webmcp-core.js) and fetches
// without going through this file's `api`, so `check` never sees the
// response — and a refusal arrives as a RESULT (`isError` plus
// `Request failed (401): …`), never as a rejection. Reading that text back
// is what lets the same "the session is gone, take the tools away" rule
// apply to a tool call as to a pane refresh; without it the page would keep
// offering tools that are refused for the rest of the session.
var SESSION_GONE = /^Request failed \((401|403)\)/;

function withSessionCheck(execute) {
  return async function (args) {
    var result = await execute(args);
    var first = result && result.isError && result.content && result.content[0];
    var gone = first && typeof first.text === 'string' && SESSION_GONE.exec(first.text);
    if (gone) {
      sessionGone(Number(gone[1]));
    }
    return result;
  };
}

// Returns each tool's registration (`registerPageTool`'s promise).
function registerFromManifest(manifest) {
  if (!manifest || !Array.isArray(manifest.tools)) {
    return [];
  }
  var registrations = [];
  manifest.tools.forEach(function (tool) {
    try {
      // `toolOptions` (webmcp-core.js) turns one manifest entry into the
      // registration options, `execute` included — the request it builds is
      // the same same-origin call `webmcp.js` makes for a site tool.
      var options = toolOptions(tool);
      // Session check innermost, so it sees the raw result. The progress
      // wrap goes on outside it, in `registerPageTool`.
      options.execute = withSessionCheck(options.execute);
      registrations.push(registerPageTool(options));
    } catch (error) {
      // One manifest entry `toolOptions` cannot turn into a tool is not a
      // reason to lose the rest. (A tool the browser's registrar rejects is
      // caught inside `registerPageTool`, which every page tool goes through.)
      logError(error);
    }
  });
  return registrations;
}

// `dev_compile_block` and `dev_export` are the two tools with no HTTP tool
// call behind them, for opposite reasons: compiling happens in a worker on
// this page and never reaches the server as one request, while exporting
// DOES have an endpoint (`GET /b/dev/api/export`) whose answer is a multi-megabyte zip
// — a file for the browser to download, not a tool result to hand an agent.
// Both are therefore registered here rather than projected with the `tools` of
// `/b/dev/api/tools.json`. (`dev_export_manifest`, which IS small JSON, is one
// of those — an agent inspects what an export would contain with it.)
var PAGE_LOCAL_TOOLS = {
  dev_compile_block: registerCompileTool,
  dev_export: registerExportTool
};

// Which of the two there are is the sandbox's to say: the manifest names them
// under `page_tools`, each with a `description` where the one in this file
// would promise what this sandbox does not have. Returns their registrations,
// as `registerFromManifest` does.
function registerPageLocal(manifest) {
  var named = manifest && Array.isArray(manifest.page_tools) ? manifest.page_tools : [];
  var registrations = [];
  named.forEach(function (tool) {
    if (!Object.prototype.hasOwnProperty.call(PAGE_LOCAL_TOOLS, tool.name)) {
      logError(new Error('this page has no tool ' + tool.name));
      return;
    }
    registrations.push(PAGE_LOCAL_TOOLS[tool.name](tool.description));
  });
  return registrations;
}

// ---- the tool console -----------------------------------------------------

// The page's tools for an agent — or a person — whose browser has no WebMCP:
// pick one, give it its arguments as JSON, run it, read the result. It lists
// `pageTools` and calls `execute` on the entry it picked, so there is nothing
// here that knows how a tool is invoked (see `pageTools`).
var consoleSelect = document.getElementById('dev-console-tool');
var consoleDescription = document.getElementById('dev-console-description');
var consoleSchema = document.getElementById('dev-console-schema');
var consoleArgs = document.getElementById('dev-console-args');
var consoleRun = document.getElementById('dev-console-run');
var consoleResult = document.getElementById('dev-console-result');
// The announcement for a finished run (a visually hidden `role="status"`):
// the result box itself is `aria-live="off"`, because reading pages of JSON
// aloud is not what a screen reader user asked for.
var consoleStatus = document.getElementById('dev-console-status');
var webmcpStatus = document.getElementById('dev-webmcp-status');

// A value the schema would accept for one property, as a starting point for
// whoever fills the box in — not a meaningful argument. `root` is the tool's
// whole input schema, for the `$ref`s a generated schema points into it with.
//
// `depth` bounds the walk. A schema may refer to itself (`$ref` to its own
// definition, directly or through a required property), and an unbounded walk
// of one would overflow the stack — inside `renderConsole`, taking the whole
// console and the guide's status line down with it. Past the bound the
// placeholder is `null`: a value the person replaces anyway.
var PLACEHOLDER_DEPTH = 8;

function placeholderFor(schema, root, depth) {
  depth = depth || 0;
  if (!schema || typeof schema !== 'object' || depth > PLACEHOLDER_DEPTH) {
    return null;
  }
  if (typeof schema.$ref === 'string' && schema.$ref.indexOf('#/') === 0) {
    var target = root;
    schema.$ref
      .slice(2)
      .split('/')
      .forEach(function (key) {
        target = target && target[key];
      });
    return placeholderFor(target, root, depth + 1);
  }
  if (schema.default !== undefined) {
    return schema.default;
  }
  if (Array.isArray(schema.enum) && schema.enum.length > 0) {
    return schema.enum[0];
  }
  // A nullable property — `["string", "null"]`, or an `anyOf` with a `null`
  // member — is filled with `null`. Only required properties get a
  // placeholder, so this is a key that must be sent and whose `null` is a
  // real answer: `expected_sha256: null` is "create this file". Any other
  // placeholder would be a value the caller never chose — an empty hash is
  // refused as a stale one.
  var alternatives = schema.anyOf || schema.oneOf;
  var nullable = Array.isArray(schema.type)
    ? schema.type.indexOf('null') !== -1
    : Array.isArray(alternatives) &&
      alternatives.some(function (alternative) {
        return alternative && alternative.type === 'null';
      });
  if (nullable) {
    return null;
  }
  if (Array.isArray(alternatives) && alternatives.length > 0) {
    return placeholderFor(alternatives[0], root, depth + 1);
  }
  var type = schema.type;
  if (type === 'string') {
    return '';
  }
  if (type === 'integer' || type === 'number') {
    return 0;
  }
  if (type === 'boolean') {
    return false;
  }
  if (type === 'array') {
    return [];
  }
  if (type === 'object') {
    return exampleArguments(schema, root, depth + 1);
  }
  return null;
}

// The smallest argument object a tool's input schema accepts in shape: its
// required properties, each with a placeholder. A tool that requires nothing
// gets `{}`, which is a complete call.
function exampleArguments(schema, root, depth) {
  var example = {};
  var properties = (schema && schema.properties) || {};
  ((schema && schema.required) || []).forEach(function (name) {
    example[name] = placeholderFor(properties[name], root || schema, depth || 0);
  });
  return example;
}

function selectedConsoleTool() {
  var name = consoleSelect.value;
  for (var i = 0; i < pageTools.length; i += 1) {
    if (pageTools[i].name === name) {
      return pageTools[i];
    }
  }
  return null;
}

// Show the selected tool: what it does, what it takes, and a starting point
// for its arguments. Replaces whatever was in the arguments box — the box
// belongs to the tool that is selected.
function showConsoleTool() {
  var tool = selectedConsoleTool();
  consoleRun.disabled = !tool;
  if (!tool) {
    consoleDescription.textContent = '';
    consoleSchema.textContent = '';
    consoleArgs.value = '';
    return;
  }
  consoleDescription.textContent = tool.description || '';
  consoleSchema.textContent = JSON.stringify(tool.inputSchema || {}, null, 2);
  consoleArgs.value = JSON.stringify(exampleArguments(tool.inputSchema), null, 2);
}

// Redraw the select from `pageTools`, keeping the selection when the tool it
// names is still there.
function renderConsole() {
  var previous = consoleSelect.value;
  var kept = false;
  consoleSelect.innerHTML = '';
  pageTools.forEach(function (tool) {
    var option = document.createElement('option');
    option.value = tool.name;
    option.textContent = tool.name;
    consoleSelect.appendChild(option);
    kept = kept || tool.name === previous;
  });
  consoleSelect.value = kept ? previous : pageTools.length ? pageTools[0].name : '';
  showConsoleTool();
}

// What the result box shows for one tool result: whether it failed, and the
// answer as data. A tool result carries its answer as `structuredContent`
// when the tool declared an output schema and as a text block always; the
// text is parsed when it is JSON, so the box shows one value rather than a
// string with escaped JSON inside it.
function consoleReport(result) {
  var body = null;
  if (result && result.structuredContent !== undefined) {
    body = result.structuredContent;
  } else if (result && result.content && result.content[0]) {
    body = result.content[0].text;
    try {
      body = JSON.parse(body);
    } catch (error) {
      // Not JSON — a refusal's sentence, or a plain-text answer. Shown as is.
    }
  }
  return { isError: !!(result && result.isError), result: body };
}

function showConsoleReport(report) {
  consoleResult.setAttribute('data-is-error', String(report.isError));
  consoleResult.textContent = JSON.stringify(report, null, 2);
  consoleStatus.textContent = 'Run finished: ' + (report.isError ? 'error' : 'ok');
}

// Run the selected tool with the arguments in the box, and show its result.
//
// One run at a time from the console: the button is taken away for the
// duration, so a second click cannot start a second write while the first is
// still in flight.
async function runConsoleTool() {
  var tool = selectedConsoleTool();
  if (!tool) {
    return;
  }
  // Emptied first, so a second run with the same outcome is still a change
  // the status region announces.
  consoleStatus.textContent = '';
  var args;
  try {
    args = JSON.parse(consoleArgs.value.trim() === '' ? '{}' : consoleArgs.value);
  } catch (error) {
    showConsoleReport({ isError: true, result: 'The arguments are not valid JSON: ' + error.message });
    return;
  }
  if (args === null || typeof args !== 'object' || Array.isArray(args)) {
    showConsoleReport({ isError: true, result: 'The arguments must be a JSON object.' });
    return;
  }
  consoleRun.disabled = true;
  consoleResult.setAttribute('data-is-error', '');
  consoleResult.textContent = 'Running ' + tool.name + '…';
  log('console: ' + tool.name);
  try {
    showConsoleReport(consoleReport(await tool.execute(args)));
  } catch (error) {
    // A tool reports its failures as results; a throw is the page's own
    // machinery failing under it, and the caller still needs to be told.
    logError(error);
    showConsoleReport({
      isError: true,
      result: error && error.message ? error.message : String(error)
    });
  } finally {
    // Only if the tools are still there: a run that ended the session has
    // emptied the console, and the button must stay off with it.
    consoleRun.disabled = !selectedConsoleTool();
  }
}

consoleSelect.addEventListener('change', showConsoleTool);

// Whether this page's own tools are in: set once both of its registrars —
// `tools.json`'s and the page-local one — have run, and the guide's sentence
// about them written. Until then the sentence is not the `webmcp.js` load
// listener's to write — and after a lost session the abort handler's
// sentence stands.
var toolsAnnounced = false;

// How many tools `webmcp.js` — the site's own registrar, on every page — has
// registered in this tab, or `null` while that is not known: the script has
// not run (it is the last one in the body and this one may run first), or a
// load of its own — its first, or a refresh after a runtime rebuild — has
// not settled (`count()` answers `null` then).
function siteToolCount() {
  var site = window.__impresspressWebmcp;
  return site ? site.count() : null;
}

// How many tools the console runs, how many of them an agent in this tab
// has, and how many the browser refused — every number the page states about its own tools
// (the guide's sentence and the log's line) is read here, from the two lists
// `registerPageTool` fills: `pageTools`, what the console runs, and
// `webmcp.names()`, what the browser's registries accepted of it. Only called
// once both of this page's registrars (`registerFromManifest`,
// `registerPageLocal`) have run and every registry has answered, so a tool
// added to either is counted without anything here changing.
function workspaceToolCounts() {
  var registered = webmcp.names().length;
  return {
    console: pageTools.length,
    registered: registered,
    refused: pageTools.length - registered
  };
}

// Say which way an agent reaches the tools in this browser. The guide is
// where a person — or an agent reading the page — looks first, so it must not
// describe tools the browser was never handed — nor miscount the ones it
// was: an agent in this tab has the site's own tools as well as this page's.
//
// The sentence's numbers for this page's own tools come from
// `workspaceToolCounts`, as the log's do; the site's from `webmcp.js`
// (`siteToolCount`).
function describeTools() {
  if (!hasWebmcp) {
    webmcpStatus.textContent =
      'This browser has no WebMCP: use the Tool console below, or the file editor.';
    return;
  }
  var counts = workspaceToolCounts();
  var workspace = counts.registered;
  var refused = counts.refused;
  var site = siteToolCount();
  // The tools the console runs that an agent was not handed, said after
  // whatever the agent has — `whom` names the ones the agent does have.
  function refusedSentence(whom) {
    return 'The Tool console below runs ' + whom + ', and the ' + refused + ' the browser refused.';
  }
  var sentence;
  if (site === null || site === 0) {
    // No number for the site's tools: the workspace clause stands alone,
    // and the site gets a sentence of its own.
    sentence =
      'the ' +
      workspace +
      ' workspace tools are registered for an agent in this tab' +
      (refused === 0
        ? ', and the Tool console below runs the same tools. '
        : '. ' + refusedSentence('them') + ' ') +
      (site === null
        ? "The site's own tools are still being registered."
        : 'The site has registered none of its own.');
  } else {
    // Both registrars have a number: the total, then each one's share.
    sentence =
      (workspace + site) +
      ' tools are registered for an agent in this tab: the ' +
      workspace +
      ' workspace tools' +
      (refused === 0 ? ', which the Tool console below also runs,' : '') +
      " and the site's own " +
      site +
      '.' +
      (refused === 0 ? '' : ' ' + refusedSentence('the workspace tools'));
  }
  webmcpStatus.textContent = 'This browser has WebMCP: ' + sentence;
}

// The page's tools are in: say so in the guide, and once in the log. Called
// only after both of this page's registrars have run (see
// `workspaceToolCounts`).
// A later load of the site's tools rewrites the sentence alone — the log
// records this page's registration, which happened once.
function announceTools() {
  toolsAnnounced = true;
  describeTools();
  var counts = workspaceToolCounts();
  if (!hasWebmcp) {
    log('this browser has no WebMCP — ' + counts.console + ' tools are in the Tool console');
    return;
  }
  log(
    'registered ' +
      counts.registered +
      ' workspace tools' +
      (counts.refused === 0
        ? ''
        : '; the browser refused ' + counts.refused + ', which the Tool console still runs')
  );
}

// `webmcp.js` announces every load it finishes — its first, and each
// refresh after a runtime rebuild (`observe`) — so the count follows it.
window.addEventListener('impresspress:webmcp-loaded', function () {
  if (toolsAnnounced && hasWebmcp && !abort.signal.aborted) {
    describeTools();
  }
});

// The tools are fetched whether or not the browser has WebMCP: the console
// needs them either way. Settles once they, or why there are none, are on the
// page.
var toolsShown = api
  .get('/b/dev/api/tools.json')
  .then(json)
  .then(function (manifest) {
    // A session lost before the list arrived (another request's 401/403)
    // has already removed the tools and said so: hand out nothing now.
    if (abort.signal.aborted) {
      return;
    }
    var registrations = registerFromManifest(manifest).concat(registerPageLocal(manifest));
    renderConsole();
    // Counted once every registry has answered: one that answers with a
    // promise (Codex's) has not accepted anything until it settles.
    return Promise.all(registrations);
  })
  .then(function () {
    // A session lost while the registries answered has taken the tools away
    // and said so; announcing them now would contradict it.
    if (!abort.signal.aborted) {
      announceTools();
    }
  })
  .catch(function (error) {
    logError(error);
    // Said on the page, not only in the log: without the tools there is no
    // console to use, and a guide left blank would read as "still loading".
    // Run ships disabled and nothing has enabled it. Not when the session is
    // what went (a 401/403 aborts, and the abort handler has already said so).
    if (!abort.signal.aborted) {
      webmcpStatus.textContent =
        'The tools could not be loaded, so the Tool console is empty. Reload the page to try ' +
        'again; the file editor still works.';
    }
  });

// `pagehide`, not `unload`: it is the event a bfcache-eligible navigation
// actually fires, and it fires on the tab being closed as well.
//
// `event.persisted` is the half that matters. It is `true` when the document
// is going INTO the back/forward cache rather than away for good — it can
// come back, on Back, with its JS state intact and its session cookie still
// valid. Aborting there would be permanent (an `AbortController` cannot be
// reset), so the restored page would look alive while every tool it
// registered had been unregistered, `withProgress` short-circuited on
// `abort.signal.aborted`, and the log claiming the session expired. Nothing
// but a manual reload would bring it back. A frozen document's tools are not
// reachable by an agent on whatever page replaced it, so there is nothing to
// tear down while it sits there; if it is evicted instead of restored, the
// document is discarded and its registrations (on whichever registry the
// browser provides) go with it.
window.addEventListener('pagehide', function (event) {
  if (event.persisted) {
    return;
  }
  abort.abort();
});

abort.signal.addEventListener('abort', function () {
  // Nothing in flight is handed `abort.signal` — `api.get`/`api.post` only
  // ever pass `credentials` — so every mutating call still in flight WILL
  // reach its own `finally` and decrement `outstanding`. Resetting it here
  // is therefore just the interval's teardown, not a substitute for those
  // decrements; `withProgress` (above) is what keeps them from taking the
  // count negative or restarting the interval afterwards.
  outstanding = 0;
  stopPolling();
  unregisterPageTools();
  // The console goes with them: its tools are the same tools, and every one
  // of them would now be refused.
  pageTools = [];
  renderConsole();
  webmcpStatus.textContent =
    'The session expired and the workspace tools were removed. ' +
    (signedOut ? 'Open /b/dev/enter: the tools are there again.' : 'Sign in again.');
  log(
    'session expired — workspace tools removed; ' +
      (signedOut ? 'open /b/dev/enter for a new one' : 'sign in again')
  );
});

// ---- files and the editor -------------------------------------------------

// The file in the textarea: its path and the hash it had when it was read.
// The hash is what every write and delete sends back as `expected_sha256`,
// so a change the agent made under the human's feet is refused with a 409
// rather than silently overwritten.
var current = null;

var list = document.getElementById('dev-file-list');
var text = document.getElementById('dev-editor-text');
var title = document.getElementById('dev-editor-title');
var saveButton = document.getElementById('dev-save');
var saveStatus = document.getElementById('dev-save-status');

// What stands beside Save. "Saved" goes with the next change to the text; that
// a save is under way or has failed stays until the next save or another file.
var saysSaved = false;

function showStatus(words, isError) {
  saysSaved = false;
  saveStatus.textContent = words;
  saveStatus.setAttribute('data-is-error', String(Boolean(isError)));
}

function showFailed(words) {
  showStatus(words, true);
  log(words);
}

text.addEventListener('input', function () {
  if (saysSaved) {
    showStatus('');
  }
});

// Whether the box holds something the workspace was not given.
function hasUnsavedText() {
  return current !== null && text.value !== current.text;
}

window.addEventListener('beforeunload', function (event) {
  if (hasUnsavedText()) {
    event.preventDefault();
  }
});

// Opening, saving and deleting go one after another, in the order they were
// clicked: a file is not taken out of the box while its save is under way, and
// a second save has the hash the first one brought.
var lastTurn = Promise.resolve();

function inTurn(work) {
  var done = lastTurn.then(work);
  lastTurn = done.catch(function () {});
  return done;
}

// The textarea and Save move together, and that pairing is load-bearing. A
// binary file leaves the box holding a PLACEHOLDER, not the file; saving it
// would write `(binary file, N bytes)` back as utf8 — with a matching
// `expected_sha256`, so the conflict check waves it through — destroying the
// file and publishing a generation for the loss. Locking the box without
// locking the button leaves exactly that one click available.
function setEditorEnabled(enabled) {
  text.disabled = !enabled;
  saveButton.disabled = !enabled;
}

async function loadFiles() {
  var files = (await json(await api.get('/b/dev/api/files'))).files;
  // The Compile button's block list is a projection of the SAME listing, not
  // a second request: the workspace's blocks are exactly the `blocks/<name>/`
  // prefixes in it, and asking twice would let the two panes disagree about
  // a block an agent had just created or removed.
  renderBlockChoices(files);
  list.innerHTML = '';
  // A button per file, not a link: opening a file swaps the editor's
  // contents and goes nowhere, so a link (`href="#"`) would announce a
  // navigation that never happens. `aria-current` marks the open file for a
  // screen reader and is what dev.css highlights.
  files.forEach(function (file) {
    var li = document.createElement('li');
    var button = document.createElement('button');
    button.type = 'button';
    button.className = 'dev-file';
    button.textContent = file.path;
    button.setAttribute('data-path', file.path);
    if (current && current.path === file.path) {
      button.setAttribute('aria-current', 'true');
    }
    button.addEventListener('click', function () {
      openFile(file).catch(logError);
    });
    li.appendChild(button);
    list.appendChild(li);
  });
}

// `entry` is a file of the list, or the one that was just created: its path
// and its hash.
function openFile(entry) {
  return inTurn(function () {
    return replaceOpenFile(entry);
  });
}

async function replaceOpenFile(entry) {
  if (
    hasUnsavedText() &&
    !(await window.impresspressConfirm({
      question: 'What you typed in ' + current.path + ' is not saved. Open ' + entry.path + ' without it?',
      label: 'Open without saving',
      tone: 'danger'
    }))
  ) {
    return;
  }
  // Nothing is typed into a box that is about to be filled.
  setEditorEnabled(false);
  try {
    var response = await api.post('/b/dev/api/files/read', { path: entry.path });
    var file = response.ok ? await json(response) : await damagedFile(entry, response);
    title.textContent = file.path;
    // A binary file has no text to edit. Say what it is and lock the box,
    // rather than dropping base64 into an editor that would write it back as
    // literal text on the next save.
    text.value =
      file.encoding === 'utf8' ? file.content : '(binary file, ' + file.size + ' bytes)';
    current = {
      path: file.path,
      sha256: file.sha256,
      editable: file.encoding === 'utf8',
      // As the box has it, with its own line ends.
      text: text.value,
      // What was sent since the last save that was answered.
      sent: []
    };
    showStatus('');
  } finally {
    setEditorEnabled(current !== null && current.editable);
  }
  await loadFiles();
}

// What to open when the read of `entry` was refused with `response`: a file
// whose stored content is damaged. Nothing can be shown of it, and the answer
// says what helps, to write the file again or to delete it. Both are done with
// the open file, so it is opened with an empty box and the hash the list has.
//
// Told, not logged: the human clicked it, and the empty box needs a reason.
// Any other refusal opens nothing.
async function damagedFile(entry, response) {
  var body = await refusalBody(response);
  var said = refusalMessage(body, 'Opening ' + entry.path + ' was refused (' + response.status + ').');
  if (!body || body.error !== 'DataLoss') {
    throw new Error(said);
  }
  tell(said);
  return { path: entry.path, sha256: entry.sha256, encoding: 'utf8', content: '' };
}

// A refusal's parsed body, or `null` when it has no shape either reader
// below can use.
//
// Every `/b/dev` refusal answers JSON: a `FileConflict` for a stale hash,
// and `{error, message}` for everything else (`no_store_error` /
// `no_store_error_status`, `blocks/dev/mod.rs`). What is NOT guaranteed is
// that the response came from the block at all — an intermediary's HTML
// error page, or a truncated body, parses to nothing or to a bare string,
// and neither `'current_sha256' in body` nor `body.message` may be asked of
// those (`in` throws a `TypeError` on a non-object, which would escape as a
// raw JS error into the log in place of the server's own explanation).
//
// This covers the 401/403 too, which `check` has already turned into a
// teardown by the time a caller gets here. The log line that teardown writes
// says the tools are gone; it does not say the click that provoked it did
// nothing. Both are worth saying, and the human asked for one of them.
async function refusalBody(response) {
  return parsedRefusal(await response.text());
}

function parsedRefusal(text) {
  try {
    var body = JSON.parse(text);
    return body && typeof body === 'object' ? body : null;
  } catch (error) {
    return null;
  }
}

// `/b/dev/api/files/write` answers 409 for two UNRELATED reasons that
// happen to share a status: a real hash conflict (`FileConflict` —
// `path`/`current_sha256`/`current_size`, and `current_sha256` is present
// even when its value is `null`) and the block-count quota refusal
// (`QuotaError::TooManyBlocks`, `files.rs` — a bare `{error, message}`, no
// `current_sha256` at all, because "the workspace's shape conflicts with a
// limit" is not a hash conflict). The status alone cannot tell them apart —
// only the body's shape can.
function isFileConflict(body) {
  return body !== null && 'current_sha256' in body;
}

// The server's own words for a refusal, or `fallback` when the body carries
// none. The refusals the human sees most — a path outside the workspace, a
// quota, a file that is not there — all say something specific and useful,
// and none of it survives being replaced by a status code.
function refusalMessage(body, fallback) {
  return (body && typeof body.message === 'string' && body.message) || fallback;
}

// Say how many of the oldest versions went to make room for a change.
function logDropped(written) {
  var count = written.dropped_generations;
  if (count) {
    log(
      'to make room, the ' +
        (count === 1 ? 'oldest version was' : count + ' oldest versions were') +
        ' removed'
    );
  }
}

// Save, Delete and New file each decide whether there is anything to do
// BEFORE entering `withProgress`, never inside it: a call that asked nothing
// of the sandbox is not a mutating call, and inside the wrapper its
// `undefined` would read as "published no generation" and reload the
// preview for a no-op.
function save() {
  // `text.disabled` is the second half of the guard, not a UI detail: a
  // disabled box holds a placeholder rather than the file's content (see
  // `setEditorEnabled`), and the button being disabled too is not something
  // this function may assume — a caller could reach it another way.
  if (!current || text.disabled) {
    return Promise.resolve();
  }
  var file = current;
  return inTurn(function () {
    return current === file ? writeOpenFile(file) : undefined;
  });
}

var writeOpenFile = withProgress(async function (file) {
  showStatus('Saving…');
  try {
    return await sendFile(file, text.value);
  } catch (error) {
    showFailed(
      'It is not known whether ' + file.path + ' was saved (' + error.message + '). Press Save again.'
    );
  }
});

async function sha256(content) {
  var hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(content));
  return Array.from(new Uint8Array(hash), function (byte) {
    return byte.toString(16).padStart(2, '0');
  }).join('');
}

async function sendFile(file, content) {
  var send = function () {
    return api.post('/b/dev/api/files/write', {
      path: file.path,
      content: content,
      expected_sha256: file.sha256
    });
  };
  file.sent.push(content);
  var response = await send();
  var body = response.ok ? null : await refusalBody(response);
  // The other change can be our own: a save that was stored and not answered.
  // It is sent again from there, because it may not have reached the site.
  if (
    isFileConflict(body) &&
    (await Promise.all(file.sent.map(sha256))).includes(body.current_sha256)
  ) {
    file.sha256 = body.current_sha256;
    response = await send();
    body = response.ok ? null : await refusalBody(response);
  }
  // EVERY refusal is an answer to the click and is said beside the button.
  // "Failed" and not "was not saved": the file can be stored and the site not
  // have it, when what was stored could not go live.
  if (!response.ok) {
    var why;
    if (signedOut && !signedOut.hidden) {
      why = 'you are signed out.';
    } else if (isFileConflict(body)) {
      why = body.current_sha256
        ? 'it was changed elsewhere. Copy your text and open the file again.'
        : 'it was deleted elsewhere. Copy your text and make the file again with New file.';
    } else {
      // Not a hash conflict — show the server's own explanation.
      why = refusalMessage(body, 'the answer was ' + response.status + '.');
    }
    showFailed('Saving ' + file.path + ' failed: ' + why);
    return;
  }
  var written = await json(response);
  file.sha256 = written.sha256;
  file.text = content;
  file.sent = [];
  showStatus(hasUnsavedText() ? 'Saved, without what you typed since.' : 'Saved.');
  saysSaved = true;
  log(
    'saved ' +
      written.path +
      (written.generation ? ' — generation ' + written.generation.id : ' (staged, not published)')
  );
  logDropped(written);
  if (written.generation) {
    renderProgress(written.generation.id, written.progress);
  }
  // `withProgress` reads the generation off it (`publishedGeneration`).
  return written;
}

// Asked in the page's shared confirm dialog (`window.impresspressConfirm`,
// `ui/assets/chrome.js`): "Delete file", in danger red, Cancel focused.
async function remove() {
  if (!current) return;
  var file = current;
  var confirmed = await window.impresspressConfirm({
    question: 'Delete ' + file.path + '?',
    label: 'Delete file',
    tone: 'danger'
  });
  if (!confirmed) return;
  return inTurn(function () {
    return deleteFile(file);
  });
}

var deleteFile = withProgress(async function (file) {
  var path = file.path;
  var response = await api.post('/b/dev/api/files/delete', {
    path: path,
    expected_sha256: file.sha256
  });
  // Same rule as `save` and `create`: the human clicked Delete and confirmed
  // it. A stale hash (409 — someone else changed the file since it was
  // opened, which is exactly the case `expected_sha256` exists to catch) or
  // a file already gone (404) is the answer to that click, not a log line.
  if (!response.ok) {
    var body = await refusalBody(response);
    if (isFileConflict(body)) {
      tell('Changed elsewhere since it was opened. Reopen ' + path + ' before deleting.');
    } else {
      tell(
        refusalMessage(body, 'Delete of ' + path + ' was refused (' + response.status + ').')
      );
    }
    return;
  }
  var deleted = await json(response);
  // Another file can have been opened since the click.
  if (current === file) {
    current = null;
    // The markup's own words for an editor with nothing in it (`page.rs`):
    // this element labels the textarea, so it says what the box holds.
    title.textContent = 'No file open';
    text.value = '';
    setEditorEnabled(false);
    showStatus('');
  }
  log('deleted ' + path);
  if (deleted.generation) {
    renderProgress(deleted.generation.id, deleted.progress);
  }
  // `withProgress` reads the generation off it (`publishedGeneration`).
  return deleted;
});

function create() {
  // Without the compiler's pane there are no blocks, only the site's files.
  var path = window.prompt(
    compileSelect
      ? 'New file path (site/... or blocks/<name>/...)'
      : 'Name of the new file, for example site/news.html'
  );
  if (!path) {
    return Promise.resolve();
  }
  return createFile(path);
}

var createFile = withProgress(async function (path) {
  // `expected_sha256: null` is "I expect nothing here" — writing over an
  // existing file by accident is a 409, not a silent overwrite.
  var response = await api.post('/b/dev/api/files/write', {
    path: path,
    content: '',
    expected_sha256: null
  });
  // Told, not logged, on EVERY refusal. The human just typed this path; that
  // it already names a file (409), is not a path the workspace accepts (400
  // — by far the likeliest answer to something typed freehand into a
  // `prompt()`), or that the workspace hit a quota (409/413) is all an answer
  // to what they asked for, and a line in the log they have to go looking
  // for reads as "nothing happened".
  if (!response.ok) {
    var body = await refusalBody(response);
    if (isFileConflict(body)) {
      tell(path + ' already exists. Open it from the file list instead.');
    } else {
      tell(
        refusalMessage(body, path + ' was refused (' + response.status + ').')
      );
    }
    return;
  }
  var created = await json(response);
  await openFile(created);
  log('created ' + path);
  logDropped(created);
  // `withProgress` reads the generation off it (`publishedGeneration`).
  return created;
});


// ---- the packaged compiler -------------------------------------------------

// Where the browser Rust toolchain announces itself.
//
// It is a STATIC file, not an API route: `examples/dev-sandbox/impresspress
// .toml` overlays `compiler/dist/` onto `/__impresspress_dev/compiler/` and
// puts that prefix on the service worker's bypass list, because it is ~72 MiB
// of composed wasm that must never go through the runtime. So the page asks
// the host for it directly (plain `fetch`, not `api.get` — there is no session
// to carry and no 401/403 to react to), and a build that never ran the
// compiler overlay simply 404s.
var COMPILER_MANIFEST_URL = '/__impresspress_dev/compiler/manifest.json';

// The compiler's pane is there only where blocks are compiled. In a sandbox of
// pages it is not, and nothing below asks for a toolchain or draws one.
var compileButton = document.getElementById('dev-compile');
var compilerVersionEl = document.getElementById('dev-compiler-version');

// The manifest this build shipped, or `null` while there is none. What the
// Compile button will hand to `new BrowserRustCompiler(...)`; the page never
// guesses a worker URL, because `manifest.entry` is the only path that
// carries the pinned toolchain's version.
var compilerManifest = null;

// `GET /b/dev/api/guest`'s answer — the guest SDK crate the compiler session
// is started from — or `null` until the first compile asks for it. Fetched
// once per page: the session is built from it, and a page that re-fetched it
// mid-session would report a version its worker did not build.
var guestCrate = null;

// MiB, not MB, and `1048576` rather than a round million: `total_bytes` is a
// byte count, and every other figure published about this toolchain — the
// build script's own summary, the README's, the 24 MiB per-file asset limit
// the verifier enforces — is binary. Labelling 71.6 MiB as "75.1 MB" would be
// the same number told two ways on one page.
function describeCompiler(manifest) {
  return 'Compiler v' + manifest.version + ' · ' + (manifest.total_bytes / 1048576).toFixed(1) + ' MiB';
}

// Ask the host what toolchain this build carries, and say so on the page.
//
// `cache: 'no-store'` because the manifest is the one file in the compiler
// tree whose URL does NOT carry the version — every other one does, which is
// what makes them immutable. A cached manifest is a page pointing at a
// toolchain this build does not ship, and the failure it produces (a 404 on a
// worker script) is a long way from its cause. It is a few hundred bytes once
// per page load.
async function discoverCompiler() {
  var response = await fetch(COMPILER_MANIFEST_URL, { cache: 'no-store' });
  // Not an error: a bundle built without the compiler overlay is a legitimate
  // build — CI's foundations run is one — and the honest thing is a button
  // that says why it cannot be pressed rather than one that fails on click.
  if (response.status === 404) {
    log('no compiler in this build');
    updateCompileButton();
    return;
  }
  if (!response.ok) {
    throw new Error('HTTP ' + response.status + ' for ' + COMPILER_MANIFEST_URL);
  }
  compilerManifest = await response.json();
  compilerVersionEl.textContent = describeCompiler(compilerManifest);
  updateCompileButton();
  log('compiler ' + compilerManifest.version + ' available');
  warmCompiler();
}

// ---- compiling a block ----------------------------------------------------

// Where a block's sources live, and the string every path under one starts
// with. `workspace::BLOCKS_PREFIX` on the other side.
var BLOCKS_PREFIX = 'blocks/';

// Which block the Compile button acts on.
//
// Assigned here rather than beside the file pane's own elements because it
// belongs to the compiler, and the ordering works out either way: nothing
// calls `loadFiles` until the first-paint block at the bottom of this file,
// which is below this line.
var compileSelect = document.getElementById('dev-compile-block');

// The blocks in the workspace, as `renderBlockChoices` last saw them.
var blockNames = [];

// Whether a compile is running, whoever started it.
//
// Both entries into `compileBlock` — the button and `dev_compile_block` —
// set it, and both are REFUSED by it while it is set, because a second build
// is the same waste however it was asked for. Nothing below this line refuses
// one: the WORKER rejects a concurrent `compile`, but the adapter never lets
// it see one (`compiler-adapter.js`: "the queue therefore lives here"), so a
// second call would queue up a whole second snapshot and eighty more seconds
// of rustc for an answer the first one is already producing. Read by
// `updateCompileButton` and by `compileBlock`; see both.
var compileInFlight = false;

// Whether Compile can be pressed, and why not when it cannot.
//
// It takes TWO things this page learns separately and in no fixed order: a
// toolchain (the manifest, fetched once at load) and something to compile (a
// `blocks/<name>/` prefix in the file listing, refreshed after every mutating
// call). Either answer can arrive first, so both write their fact and call
// this, and this is the only place the button's state is decided — two call
// sites each setting `disabled` would race, and whichever landed second would
// win regardless of what it knew.
//
// A disabled button with a reason on it, rather than an enabled one that
// explains itself in an alert after the fact: the page already knows there is
// nothing to compile, and offering the click anyway is a promise it cannot
// keep.
function updateCompileButton() {
  // First, because while a compile runs it is the whole answer: there IS a
  // toolchain and there IS a block, and the button must still not be
  // pressable. Set from `compileBlock`, so an agent's `dev_compile_block`
  // greys it out exactly as the button's own click does.
  if (compileInFlight) {
    compileButton.disabled = true;
    compileButton.title = 'A compile is already running';
    return;
  }
  if (!compilerManifest) {
    compileButton.disabled = true;
    compileButton.title = 'No compiler in this build';
    return;
  }
  if (!blockNames.length) {
    compileButton.disabled = true;
    compileButton.title = 'No block to compile yet — create one with dev_create_block';
    return;
  }
  compileButton.disabled = false;
  compileButton.title = '';
}

// The workspace's blocks, as the Compile button's options.
//
// Derived from the file listing rather than kept as its own state: a block
// IS a `blocks/<name>/` prefix with files under it (there is no block
// record until one compiles), so the listing is the only honest source. The
// listing arrives in path order, so the names come out sorted without
// sorting.
function renderBlockChoices(files) {
  if (!compileSelect) {
    return;
  }
  var names = [];
  files.forEach(function (file) {
    if (file.path.indexOf(BLOCKS_PREFIX) !== 0) {
      return;
    }
    var name = file.path.slice(BLOCKS_PREFIX.length).split('/')[0];
    if (name && names.indexOf(name) < 0) {
      names.push(name);
    }
  });
  // Every mutating call refreshes the panes, so this runs while a human may
  // have a block picked and be reaching for Compile. Their choice is read
  // back and restored; a block that has since been removed is simply gone,
  // and the select falls back to its first option.
  var chosen = compileSelect.value;
  compileSelect.innerHTML = '';
  names.forEach(function (name) {
    var option = document.createElement('option');
    option.value = name;
    option.textContent = name;
    compileSelect.appendChild(option);
  });
  if (names.indexOf(chosen) >= 0) {
    compileSelect.value = chosen;
  }
  blockNames = names;
  updateCompileButton();
  warmCompiler();
}

/** Lowercase hex SHA-256 of a string, the form the build row records. */
async function sha256Hex(text) {
  var digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  return Array.prototype.map
    .call(new Uint8Array(digest), function (byte) {
      return byte.toString(16).padStart(2, '0');
    })
    .join('');
}

// The artifact as `artifact_base64`.
//
// `btoa` takes a string, so the bytes go through `String.fromCharCode` — and
// that has to be chunked, because `apply` spreads its array into ARGUMENTS
// and a 4 MiB module would be four million of them, which overflows the call
// stack in every engine. 0x8000 is the conventional slice: comfortably under
// every engine's argument limit, and 128 iterations at the sandbox's 4 MiB
// ceiling.
function toBase64(bytes) {
  var CHUNK = 0x8000;
  var parts = [];
  for (var i = 0; i < bytes.length; i += CHUNK) {
    parts.push(String.fromCharCode.apply(null, bytes.subarray(i, i + CHUNK)));
  }
  return btoa(parts.join(''));
}

// The compiler's own stages, as log lines.
//
// They are NOT activation phases and are deliberately kept off the ladder:
// `download`/`initializing`/`compiling` happen in a worker on this page,
// before the server has been told anything at all, while every step of the
// ladder is a phase of an activation the SERVER is running. A panel that
// mixed them would be claiming the site was being republished while a
// toolchain downloaded.
//
// De-duplicated on the rendered line, because the toolchain reports its
// ~72 MiB download by chunks and the log holds 200 lines — without this one
// cold start would flush everything else out of the panel.
var lastProgressLine = null;

function appendProgress(progress) {
  var line = 'compiler: ' + progress.stage;
  if (progress.total > 0) {
    line += ' ' + Math.floor((progress.loaded / progress.total) * 100) + '%';
  }
  if (progress.detail) {
    line += ' — ' + progress.detail;
  }
  if (line === lastProgressLine) {
    return;
  }
  lastProgressLine = line;
  log(line);
}

// The one compiler session this page ever has.
//
// Kept across compiles because `BrowserRustCompiler` replaces its own worker
// after a cancel, a timeout or a protocol violation and stays usable
// (compiler-adapter.js): the instance outlives the workers it owns, so
// throwing it away here would only discard a toolchain that is already
// downloaded and instantiated.
var compiler = null;

async function ensureCompiler(onProgress) {
  // Not something the agent did, and not something a retry fixes: this
  // bundle was built without the compiler overlay. `discoverCompiler` has
  // already said so on the button; this is the same fact reaching a tool
  // call, and it is the one compile failure that is an `isError` rather than
  // a result — there is no build to report on.
  if (!compilerManifest) {
    throw new Error('No compiler in this build.');
  }
  if (!compiler) {
    if (!guestCrate) {
      // Named, because the caller is a compile: a bare transport or HTTP
      // error would read as the build's own failure. `guestCrate` is only
      // assigned on success, so the next compile fetches again.
      try {
        guestCrate = await json(await api.get('/b/dev/api/guest'));
      } catch (error) {
        throw new Error(
          'fetching the guest crate: ' + (error && error.message ? error.message : String(error))
        );
      }
    }
    compiler = new BrowserRustCompiler(compilerManifest, { guest: guestCrate });
  }
  // Idempotent, and the only place the toolchain's start-up is paid for: a
  // later compile joins whatever worker this one leaves behind.
  await compiler.initialize(onProgress);
  return compiler;
}

// Whether the toolchain has been asked to start ahead of a compile.
//
// One-shot on purpose. `ensureCompiler` is idempotent while a start is in
// flight or has succeeded, but the adapter clears its latch when a start
// FAILS, and a warm-up re-armed by every listing refresh would retry a broken
// toolchain after every write. The compile path keeps its own retry — a
// failed warm-up costs the first compile its start-up and nothing else.
var compilerWarmStarted = false;

// Start the toolchain before anyone asks for a build.
//
// Two facts have to hold and they arrive in either order: a compiler in this
// build (`discoverCompiler`) and a block to compile (`renderBlockChoices`).
// Both call this, and whichever lands second starts the worker. A workspace
// with no block never starts it: a visitor editing site files pays neither
// the download nor the memory. Design: spec 2026-09-29 dev-block-compile-speed §2.2.
//
// The progress goes through `appendProgress`, the same sink a compile uses,
// and only the FIRST `initialize` caller sees the download — so a compile
// that joins this start-up mid-flight still has it in the log. The ready line
// names the bundle version rather than rustc's: `ensureCompiler` hands back
// the session, not what `initialize` resolved with, and the compile result
// already records rustc's own version.
function warmCompiler() {
  if (compilerWarmStarted || !compilerManifest || blockNames.length === 0) {
    return;
  }
  compilerWarmStarted = true;
  log('compiler: starting ahead of the first compile');
  ensureCompiler(appendProgress)
    .then(function () {
      log('compiler: ready (' + compilerManifest.version + ')');
    })
    .catch(function (error) {
      log('compiler: start-up failed (' + error.message + '); the first compile will retry');
    });
}

// One compiler diagnostic, as the sandbox's own wire type.
//
// A copy, and deliberately nothing more. The two types carry the same six
// fields with the same meanings; the only work here is spelling "absent" the
// way the wire does, which is `null` for each optional field:
//
//   * `code` — `compiler/src/protocol.ts` leaves it out when rustc gave the
//     diagnostic no number, and `validation::Diagnostic.code` is an
//     `Option<String>` for exactly that case, so `undefined` → `null` rather
//     than a value the page made up. (`JSON.stringify` drops an undefined
//     field, and serde would then see a missing key, not an explicit one.)
//   * `file`, `line`, `column` — the protocol types them as a string and two
//     numbers with no absent value, so a diagnostic about no place in the
//     source (the worker's `artifact-missing`, the adapter's `link-error`)
//     arrives as `''` and `0`. Neither is a place: a file has a name and
//     rustc's lines and columns are 1-based. They go out as `null`, the same
//     as the page's own `compile-timeout`, and as `validation::Diagnostic`'s
//     `Option`s mean.
//
// Nothing is re-checked: `compiler-adapter.js` validates every diagnostic's
// shape before `compile` resolves (`malformedDiagnostic`) and treats a
// malformed one as a protocol violation, so a guard here would be a second
// opinion about a value that cannot reach this function.
function stageDiagnostic(diagnostic) {
  return {
    severity: diagnostic.severity,
    code: diagnostic.code === undefined ? null : diagnostic.code,
    message: diagnostic.message,
    file: diagnostic.file === '' ? null : diagnostic.file,
    line: diagnostic.line > 0 ? diagnostic.line : null,
    column: diagnostic.column > 0 ? diagnostic.column : null
  };
}

// What cargo will call the built `.wasm`, from a `Cargo.toml` — or `null`
// when the file names nothing.
//
// Deliberately not a TOML parser: these are the two keys that decide the
// artifact's file name and nothing else is read. The scan is per table, so a
// `name` under `[profile.release]` cannot be mistaken for one of them.
// `[lib] name` wins where it is set, because that is what cargo names a
// cdylib after; hyphens become underscores, which is the form the worker
// asks the VFS for.
function cargoArtifactStem(text) {
  var table = '';
  var names = {};
  text.split('\n').forEach(function (raw) {
    var line = raw.trim();
    if (line.charAt(0) === '[') {
      table = line;
      return;
    }
    var found = /^name\s*=\s*"([^"]*)"/.exec(line);
    if (found && (table === '[package]' || table === '[lib]')) {
      names[table] = found[1];
    }
  });
  var name = names['[lib]'] !== undefined ? names['[lib]'] : names['[package]'];
  return name === undefined ? null : name.replace(/-/g, '_');
}

// Read `blocks/<name>/` out of the workspace, as the compiler wants it.
//
// The worker's VFS is keyed on paths RELATIVE to the crate root — it writes
// `Cargo.toml` and `src/lib.rs`, not `blocks/hello/Cargo.toml` — so the
// workspace prefix is stripped here and nowhere else.
//
// Three things are refused here rather than handed to the compiler, each
// with its own code, because each of them reaches rustc as a failure it can
// only describe badly:
//
//   * `binary-source` — a file the sandbox could not hand back as text. A
//     skip would let the crate compile without it, quietly producing a block
//     whose sources are not the sources on disk; `include_bytes!` of an image
//     is the shape that gets a human here.
//   * `nested-source` — a path in any subdirectory the flat crate the worker
//     writes does not have: anything below `src/`, and anything below a
//     directory of its own beside `Cargo.toml`.
//   * `package-name` — a `Cargo.toml` whose package is not this block.
async function snapshotBlock(name) {
  var prefix = BLOCKS_PREFIX + name + '/';
  var listed = await json(await api.get('/b/dev/api/files?prefix=' + encodeURIComponent(prefix)));
  // A name with nothing under it is a request the caller got wrong, not a
  // verdict on a block — the same thing the files API answers with a 404,
  // and it reaches the agent the same way (`isError`). Handing an empty
  // `files` map to the compiler would instead spend a minute of rustc to
  // report that a crate with no `Cargo.toml` does not build.
  if (!listed.files.length) {
    throw new Error('there is no block at ' + prefix + ' — create one with dev_create_block');
  }
  var files = {};
  var diagnostics = [];
  // Whether this is a legacy block — one that carries its own vendored copy
  // of the guest SDK as `src/wafer_guest.rs` rather than depending on the
  // crate — and, if so, the `WAFER_GUEST_VERSION` that copy states. See the
  // read below.
  var legacy = false;
  var legacyGuestVersion = null;
  // The source manifest, one `<crate-relative path>\0<sha256>\n` line per
  // file, sorted. NUL rather than a space because a path may contain
  // anything but that, so no two different snapshots can produce one string;
  // crate-relative because that is what the compiler was given, and a digest
  // over paths it never saw would describe a different build than the one
  // that ran. The server stores it without recomputing it — it is provenance
  // for a stored build, so its only contract is with itself.
  var manifest = [];
  for (var i = 0; i < listed.files.length; i += 1) {
    var entry = listed.files[i];
    var rel = entry.path.slice(prefix.length);
    // A manifest at the root and a flat `src/` is the whole shape the worker
    // can write, and this is where that is enforced. It writes every file
    // into the VFS by path, and whether rubrc's write-file event creates the
    // intermediate directories has never been verified — so ANY path that
    // needs one would fail somewhere inside rustc or the VFS forty seconds
    // later, with a message about a module it could not find, instead of
    // failing here with the path in it. That is as true of `tests/smoke.rs`
    // and `assets/logo.svg` as it is of `src/routes/mod.rs`, so the test is
    // "a directory separator this layout does not have" rather than "a
    // second one under `src/`". Refused before the read, because nothing
    // about the contents changes the answer.
    var firstSlash = rel.indexOf('/');
    var nested =
      firstSlash >= 0 &&
      (rel.slice(0, firstSlash + 1) !== 'src/' || rel.indexOf('/', firstSlash + 1) >= 0);
    if (nested) {
      diagnostics.push({
        severity: 'error',
        code: 'nested-source',
        message:
          entry.path +
          ' is in a subdirectory, and the browser toolchain compiles a flat crate: ' +
          'Cargo.toml at the root and every source file directly in src/. ' +
          'Move it beside lib.rs.',
        file: rel,
        line: null,
        column: null
      });
      continue;
    }
    var file = await json(await api.post('/b/dev/api/files/read', { path: entry.path }));
    if (file.encoding !== 'utf8') {
      diagnostics.push({
        severity: 'error',
        code: 'binary-source',
        message:
          entry.path +
          ' is ' +
          file.encoding +
          '-encoded, and the browser toolchain compiles text. Move it out of ' +
          prefix +
          ' or delete it.',
        file: rel,
        line: null,
        column: null
      });
      continue;
    }
    files[rel] = file.content;
    manifest.push(rel + '\0' + file.sha256 + '\n');
    // cargo names the artifact after the crate, and the worker reads that one
    // file back out of the VFS by the BLOCK's name. A renamed crate therefore
    // builds cleanly and leaves nothing to collect — a green build with no
    // module, which the worker can only report as "the artifact is missing".
    // Refusing it here says which line to change.
    if (rel === 'Cargo.toml') {
      var stem = cargoArtifactStem(file.content);
      var wanted = name.replace(/-/g, '_');
      if (stem !== null && stem !== wanted) {
        diagnostics.push({
          severity: 'error',
          code: 'package-name',
          message:
            'Cargo.toml builds ' +
            stem +
            '.wasm, but this block is "' +
            name +
            '" and the sandbox reads back ' +
            wanted +
            '.wasm. `[package] name` — and `[lib] name`, if you set one — must be the ' +
            "block's name.",
          file: rel,
          line: null,
          column: null
        });
      }
    }
    // A legacy block compiles as a self-contained crate against its OWN
    // vendored module, not against the session's guest crate, so the ABI it
    // was built with is the one that copy states. The version staging checks
    // is a claim about the artifact, not about the session: reporting the
    // session's version here would record an old version-1 block as 2, pass
    // the gate, and activate it with the v1 contract. So the version is read
    // out of the copy that was compiled, and a copy edited past recognition
    // reports `null`, which staging records as `0` — "unknown" — rather than
    // a guess.
    if (rel === 'src/wafer_guest.rs') {
      legacy = true;
      var found = /WAFER_GUEST_VERSION: u32 = (\d+)/.exec(file.content);
      legacyGuestVersion = found ? Number(found[1]) : null;
    }
  }
  manifest.sort();
  return {
    files: files,
    diagnostics: diagnostics,
    legacy: legacy,
    legacyGuestVersion: legacyGuestVersion,
    sourceSha: await sha256Hex(manifest.join(''))
  };
}

// Snapshot, compile, stage — the whole of what `dev_compile_block` and the
// Compile button do, with the result they both report.
//
// The wrapper is the in-flight bookkeeping and nothing else: `#dev-compile`
// is greyed out for the duration, whichever of the two started the build,
// and it comes back however the build ended — including a throw, which is
// why this is a `finally` and not a line at each exit.
async function compileBlock(name) {
  // The flag is a lock, not just a button state. Two builds may genuinely
  // overlap — `dev_compile_block` while the button's compile runs, or an
  // agent issuing the tool twice — and letting the second through would run
  // it to completion behind the first in the adapter's queue, with the FIRST
  // one's `finally` clearing this flag and re-enabling `#dev-compile` while
  // the second was still going: a button offering a third build over a
  // running one. A throw rather than a `success: false`, per the split
  // `runCompile` documents — a refused request is a failure of the
  // machinery, not a verdict on the block, and reaches an agent as `isError`.
  // An empty name, or one that is not a string at all (`null`, a number),
  // passes the tool's `required` check — the key is there — but names no
  // block: `blocks//` has nothing in it to compile, and `String(null)` would
  // compile a block called `null`. Refused here, before the lock, as the
  // same kind of failure as the one below.
  if (typeof name !== 'string' || name === '') {
    throw new Error('the block name must be a non-empty string');
  }
  if (compileInFlight) {
    throw new Error('a compile is already running — wait for it to finish');
  }
  compileInFlight = true;
  updateCompileButton();
  try {
    return await runCompile(name);
  } finally {
    compileInFlight = false;
    updateCompileButton();
  }
}

// Where a compile's time went, as `dev_compile_block` reports it.
//
// `elapsed_ms` is the wall-clock time of the whole call — what the agent (or
// the human at the button) actually waited, from the moment the page took
// the request to the moment it answered. `timings` splits it into the four
// phases `runCompile` runs, each measured on the same clock:
//
//   * `sources_ms`   — reading `blocks/<name>/` out of the workspace;
//   * `toolchain_ms` — waiting for the compiler to be ready: on a session's
//     first compile the guest crate's fetch and the toolchain's start-up
//     (download, instantiate, sysroot, the one-time guest build) — or what
//     was left of a start-up `warmCompiler` had already begun; ~0 once up;
//   * `compile_ms`   — the build in the worker, as the page waited for it;
//   * `stage_ms`     — staging: validation, runtime rebuild, publish,
//     activation.
//
// A phase the call never reached is 0, and the four add up to `elapsed_ms`
// less the page's own bookkeeping. The worker's own figure for the build
// (`CompileResult.elapsedMs`) is not reported: it is `compile_ms` less the
// message hops and the artifact's digest, and it is the number that once
// read `813` for a call an agent waited fifty seconds on.
function compileClock() {
  var started = performance.now();
  var timings = { sources_ms: 0, toolchain_ms: 0, compile_ms: 0, stage_ms: 0 };
  return {
    timings: timings,
    // Run `work` and charge its duration to `phase`, however it ends.
    time: async function (phase, work) {
      var from = performance.now();
      try {
        return await work();
      } finally {
        timings[phase] = Math.round(performance.now() - from);
      }
    },
    elapsed: function () {
      return Math.round(performance.now() - started);
    }
  };
}

// The three steps themselves, and the result they produce.
//
// Every failure that is an ANSWER about the block comes back as
// `success: false` with diagnostics: sources the compiler cannot read, a
// crate that does not compile, a module the validator refuses. Only a
// failure of the machinery — no compiler in this build, a worker that broke
// its protocol, a request the sandbox refused — throws, and the callers turn
// that into the tool's `isError`. That split is design §7.4: an agent needs
// to know whether to fix its Rust or to stop trying.
async function runCompile(name) {
  // The ladder this page is about to draw is not the last one's. `completed`
  // survives only while it describes the live generation, and everything
  // below can end without producing a new one — a crate that does not build,
  // a staging refusal, an activation the host abandons — leaving a fully
  // green ladder standing over a compile that never landed. Dropping it here
  // costs nothing when the compile succeeds (`renderProgress` sets it again a
  // few lines later) and is the difference between an empty panel and a lie
  // when it does not. Nothing else needs this: a site write or a rollback
  // publishes a generation with a NEW id, which `renderStatus` already sees
  // is not the one `completed` describes.
  //
  // And the ladder on screen is redrawn here, not left to something else:
  // nothing else redraws it until the staging call's own result or push
  // arrives (`renderProgress`, `onGenerationActive`) or a status is read,
  // and the status is not polled while the worker compiles (the panel opens at the staging call below), so
  // forgetting `completed` without repainting would leave the PREVIOUS
  // compile's four green steps standing over this one for its whole eighty
  // seconds — the exact lie this line exists to end. `idle` is the phase
  // `renderStatus` itself draws for a sandbox with nothing in flight, and it
  // is not in `PHASES`, so every step comes out `pending`.
  var clock = compileClock();
  completed = null;
  drawLadder('idle', false);
  var snapshot = await clock.time('sources_ms', function () {
    return snapshotBlock(name);
  });
  if (snapshot.diagnostics.length) {
    log(
      'compile refused: ' +
        name +
        ' — ' +
        snapshot.diagnostics
          .map(function (diagnostic) {
            return diagnostic.code;
          })
          .join(', ')
    );
    return {
      success: false,
      cancelled: false,
      build_id: null,
      generation: null,
      diagnostics: snapshot.diagnostics,
      stdout: '',
      stderr: '',
      elapsed_ms: clock.elapsed(),
      timings: clock.timings,
      compiler_version: null,
      progress: []
    };
  }

  var session = await clock.time('toolchain_ms', function () {
    return ensureCompiler(appendProgress);
  });
  var built = await clock.time('compile_ms', function () {
    return session.compile({
      crateName: name,
      files: snapshot.files,
      onProgress: appendProgress
    });
  });
  var diagnostics = built.diagnostics.map(stageDiagnostic);
  // A compile the adapter GAVE UP ON, which is not the same failure as a
  // crate that does not build.
  //
  // `compile` RESOLVES this one rather than rejecting: `#abandonInFlight`
  // answers the abandoned build with `{ success: false, cancelled: true,
  // diagnostics: [] }` because the cancel was the page's own doing — the
  // 120 s budget is the PAGE's policy, not the worker's (compiler-adapter.js).
  // So without a word from here it would reach an agent as "your crate does
  // not compile" with zero diagnostics: the one failure that says nothing at
  // all about the block, and the one an agent would answer by rewriting Rust
  // that was never the problem. Nothing else knows what happened, so the page
  // says it — the same way it produces its own `binary-source` diagnostic.
  if (built.cancelled) {
    diagnostics = [
      {
        severity: 'error',
        code: 'compile-timeout',
        message:
          'the compile exceeded 120 s and was cancelled; the worker was recreated' +
          (built.stderr ? ' (' + built.stderr + ')' : ''),
        file: null,
        line: null,
        column: null
      }
    ].concat(diagnostics);
  }
  if (!built.success) {
    log(
      (built.cancelled ? 'compile cancelled: ' : 'compile failed: ') +
        name +
        ' (' +
        clock.timings.compile_ms +
        ' ms)'
    );
    return {
      success: false,
      cancelled: built.cancelled,
      build_id: null,
      generation: null,
      diagnostics: diagnostics,
      stdout: built.stdout,
      stderr: built.stderr,
      elapsed_ms: clock.elapsed(),
      timings: clock.timings,
      compiler_version: built.compilerVersion,
      progress: []
    };
  }

  // `compiler_version` is required and identifies the toolchain that
  // produced the stored artifact. `rustc --version` from inside the worker's
  // VFS is the better answer; the manifest's version — the pinned rubrc
  // revision every compiler URL already carries — is the honest fallback for
  // a worker that reached `ready` without reporting one.
  var compilerVersion = built.compilerVersion || compilerManifest.version;
  // The progress panel opens HERE and not around the whole compile. Staging
  // is the only part of this the HOST does — publish, rebuild the runtime,
  // activate — so it is the only part `/b/dev/api/status` can describe, and
  // the ladder is drawn from exactly those phases. Everything above ran in
  // the worker and reported through `appendProgress`; polling the status
  // through it would be a hundred-odd reads of a row that says `idle`.
  var staged = await clock.time('stage_ms', withProgress(async function () {
    return json(
      await api.post('/b/dev/api/builds/stage', {
        block_name: name,
        artifact_base64: toBase64(built.artifact),
        source_manifest_sha256: snapshot.sourceSha,
        compiler_version: compilerVersion,
        diagnostics: diagnostics,
        // A legacy block reports the version of the module it vendors;
        // every other block was built against the session's guest crate.
        // `snapshotBlock` says why.
        wafer_guest_version: snapshot.legacy ? snapshot.legacyGuestVersion : built.guestVersion
      })
    );
  }));
  if (staged.success) {
    log('compiled ' + name + ' — generation ' + staged.generation.id);
    renderProgress(staged.generation.id, staged.progress);
  } else {
    log('staging refused ' + name + ': ' + staged.diagnostics.length + ' diagnostics');
  }
  return {
    success: staged.success,
    cancelled: false,
    build_id: staged.build_id,
    generation: staged.generation,
    // The staging response already carries back the diagnostics it was sent,
    // with the validator's appended — so it is the whole account of the
    // build and the local copy is not concatenated onto it again.
    diagnostics: staged.diagnostics,
    stdout: built.stdout,
    stderr: built.stderr,
    elapsed_ms: clock.elapsed(),
    timings: clock.timings,
    compiler_version: compilerVersion,
    progress: staged.progress
  };
}

function registerCompileTool(words) {
  return registerPageTool({
    name: 'dev_compile_block',
    description:
      'Compile blocks/<name>/ with the in-browser Rust toolchain (wasm32-wasip1; the only \
dependency is the wafer_guest SDK crate, built once per session). On success the block is \
validated and activated immediately and its routes are live at /b/<name>/; on failure the result \
carries structured compiler, linker or validator diagnostics and the previous generation keeps \
serving. Read diagnostics first: stderr is the same build as text, for context. The first compile \
of a session also waits for the toolchain to download and start (tens of seconds); elapsed_ms is \
that whole wait and timings says where it went. Only one compile runs at a time.',
    inputSchema: {
      type: 'object',
      properties: {
        name: { type: 'string', minLength: 1, description: 'Block name, as used in blocks/<name>/' }
      },
      required: ['name'],
      additionalProperties: false
    },
    outputSchema: {
      type: 'object',
      properties: {
        success: { type: 'boolean' },
        cancelled: { type: 'boolean' },
        build_id: { type: ['string', 'null'] },
        generation: { type: ['object', 'null'] },
        diagnostics: {
          type: 'array',
          description:
            'Every error and warning, structured: severity, code, message, and the file and line it \
points at. A compiler diagnostic carries the code rustc gave it, if any (E0425, unused_variables); \
a linker failure is link-error, a build that left no module is artifact-missing, a compile over \
the 120 s budget is compile-timeout, and the validator adds codes of its own. A diagnostic about \
no particular place in the source, like those three, has a null file, line and column.'
        },
        stdout: {
          type: 'string',
          description:
            "The toolchain session around the build: cleaning the previous build and reading the \
module back out. Usually housekeeping, but cargo's own errors can appear here too: a Cargo.toml it \
cannot parse is reported while cleaning, before the build starts."
        },
        stderr: {
          type: 'string',
          description:
            "The build as a terminal would show it: rustc's rendered diagnostics, then cargo's \
status lines. The linker command line appears only when linking failed, and the Finished line only \
when the build succeeded."
        },
        elapsed_ms: {
          type: 'integer',
          description:
            'Wall-clock milliseconds the whole call took, from the request to this result: reading \
the sources, waiting for the toolchain, the build and activation.'
        },
        timings: {
          type: 'object',
          description:
            "elapsed_ms by phase. A phase the call never reached is 0; what the four leave of \
elapsed_ms is the page's own bookkeeping, usually a few milliseconds.",
          properties: {
            sources_ms: { type: 'integer', description: 'Reading blocks/<name>/ from the workspace.' },
            toolchain_ms: {
              type: 'integer',
              description:
                'Waiting for the in-browser toolchain to be ready. On the first compile of a session \
this is its download and start-up, including a one-time build of the wafer_guest crate; about 0 \
once it is running.'
            },
            compile_ms: { type: 'integer', description: 'The build itself: rustc, cargo and the link.' },
            stage_ms: {
              type: 'integer',
              description:
                'Validating the module and activating the generation that serves it.'
            }
          }
        },
        compiler_version: { type: ['string', 'null'] },
        progress: { type: 'array' }
      },
      required: ['success', 'diagnostics']
    },
    execute: async function (args) {
      try {
        var result = await compileBlock(args.name);
        // Both halves, because an agent may read either: the text block is
        // what a client without `outputSchema` support shows, and
        // `structuredContent` is what one with it reads.
        return {
          content: [{ type: 'text', text: JSON.stringify(result) }],
          structuredContent: result
        };
      } catch (error) {
        // Everything that is not an answer about the block: no compiler in
        // this build, a worker that broke its protocol or would not start, a
        // request the sandbox refused. A TIMEOUT does not come through here
        // — the adapter resolves that one, and `compileBlock` reports it as
        // a `compile-timeout` diagnostic above. For the violations that do,
        // the adapter has already destroyed and replaced the worker by the
        // time this runs, so the next call works.
        logError(error);
        return {
          isError: true,
          content: [
            {
              type: 'text',
              text:
                'dev_compile_block: ' +
                (error && error.message ? error.message : String(error))
            }
          ]
        };
      }
    }
  }, words);
}

// ---- exporting the site ---------------------------------------------------

// The Export button. Ships `disabled` in the markup (`page.rs`) and is
// enabled by `renderStatus` once there is a live generation — an export is a
// snapshot of what is LIVE, and `GET /b/dev/api/export` answers 400 on an
// instance that has published nothing, so a button offered before then is a
// promise the page cannot keep.
//
// Declared here rather than beside `renderStatus`, which reads it, for the
// same reason `compileButton` is declared beside the compiler: `var` hoists
// the binding, and the first `renderStatus` runs from the status fetch at the
// bottom of this file — after every line of it, including this one.
var exportButton = document.getElementById('dev-export');

// The running export's promise, or `null` when none is running.
//
// An export reads the whole runtime shell twice and builds a multi-megabyte
// archive in memory; a second one started on top of the first would do all of
// that again for a download the browser is about to replace anyway. The
// button is taken away for the duration — and, because the button is not the
// only caller, `exportSite` returns THIS promise rather than starting a
// second export (a `dev_export` tool call racing a click is two callers, and
// only one of them is a button).
var exportInFlight = null;

// What the running export was asked for: two exports are the same only when
// they have the same thing in the place of the contact form.
var requestInFlight = null;

// Whether Export can be pressed, and why not when it cannot.
//
// TWO facts, arriving from different places and in no fixed order — is
// anything published (from `renderStatus`, which polls) and is an export
// already running (from `exportSite`) — so this is the single owner of the
// button's state, exactly as `updateCompileButton` is for Compile. Two call
// sites each setting `disabled` would race, and whichever landed second would
// win regardless of what it knew: a status poll landing mid-export would
// re-enable the button under the running call.
//
// A disabled button with a reason on it, rather than an enabled one that
// explains itself after the click: the page already knows.
function updateExportButton() {
  if (exportInFlight) {
    exportButton.disabled = true;
    exportButton.title = 'Export in progress…';
    return;
  }
  // An export is a snapshot of the LIVE generation, and there is nothing to
  // snapshot until something has been published. The endpoint says the same
  // thing with a 400; the button says it without making anyone click to find
  // out.
  if (lastActiveGeneration === null) {
    exportButton.disabled = true;
    exportButton.title = 'Nothing published yet — write a site file first';
    return;
  }
  exportButton.disabled = false;
  exportButton.title = '';
}

// How long the object URL is kept alive after the click.
//
// Revoking it immediately is the classic bug: `a.click()` starts the download
// asynchronously, and a URL revoked in the same turn can be gone before the
// browser has read a byte of it. A minute is far longer than any local read
// of a blob already in memory needs, and the URL is released rather than
// leaked for the life of the page.
var OBJECT_URL_TTL_MS = 60000;

// Export once, no matter how many callers ask.
//
// A second call while one is running returns the RUNNING export's promise —
// the same object, resolving to the same manifest, having made no second
// request and started no second download. Not `null`, and not a throw: the
// tool's `execute` reads `manifest.generation_id` off whatever this returns,
// and the honest answer to "export the site" while an export of that same
// site is in flight is that export.
//
// A plain function rather than an `async` one so the promise a second caller
// gets is IDENTICAL to the first's; an `async` wrapper would adopt it into a
// new one and the no-op would be observable only by counting requests.
//
// `request` is what a person chose for the contact form (`chosenForm`), and
// nothing for an export as the site is. An export with another choice waits
// for the running one.
function exportSite(request) {
  var asked = JSON.stringify(request || null);
  if (exportInFlight) {
    if (asked === requestInFlight) {
      return exportInFlight;
    }
    var then = function () {
      return exportSite(request);
    };
    return exportInFlight.then(then, then);
  }
  // Assigned before anything awaits — `runExport()` returns its promise
  // synchronously — so two calls in the same turn cannot both get past the
  // check above. Released on EVERY exit, including the failures: a refused
  // export that left the button disabled would take the feature away for the
  // life of the page, which is a worse outcome than the refusal itself.
  requestInFlight = asked;
  exportInFlight = runExport(request).finally(function () {
    exportInFlight = null;
    updateExportButton();
  });
  updateExportButton();
  return exportInFlight;
}

// Fetch the manifest, fetch the zip, hand it to the browser as a download.
//
// The manifest first, and not only for the filename: it is what the tool
// returns as `structuredContent`, so an agent that called `dev_export` learns
// what it just downloaded — how many files, how big, how many product rows —
// without a second call. It is a summary of the very entry list the archive
// is built from (`blocks/dev/export.rs`), so the two cannot disagree.
async function runExport(request) {
  var manifest = await json(await api.get('/b/dev/api/export/manifest'));
  var response = await (request
    ? api.post('/b/dev/api/export', request)
    : api.get('/b/dev/api/export'));
  if (!response.ok) {
    throw refused('export failed: ', response.status, await response.text());
  }
  var blob = await response.blob();
  var url = URL.createObjectURL(blob);
  var link = document.createElement('a');
  link.href = url;
  link.download = 'impresspress-site-' + manifest.generation_id.slice(0, 8) + '.zip';
  // Appended to the document before the click and removed after: a detached
  // anchor's `click()` is honoured by Chromium but not by every engine, and
  // this is the one line that makes the download work everywhere.
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(function () {
    URL.revokeObjectURL(url);
  }, OBJECT_URL_TTL_MS);
  log(
    'exported generation ' +
      manifest.generation_id.slice(0, 8) +
      ' — ' +
      manifest.files.length +
      ' files, ' +
      (manifest.total_bytes / 1048576).toFixed(1) +
      ' MiB'
  );
  return manifest;
}

// ---- the contact form in a download ---------------------------------------

// Only a sandbox of pages has the question (`page.rs`'s `form_choice`): the
// form does not work on ordinary hosting, and where the site goes only the
// person knows.
var formChoice = document.getElementById('dev-form-choice');
var formMail = document.getElementById('dev-form-mail');
var formAddress = document.getElementById('dev-form-address');
var formAddressError = document.getElementById('dev-form-address-error');
var formLeaveOut = document.getElementById('dev-form-leave-out');
var formKeep = document.getElementById('dev-form-keep');
var downloadForm = document.getElementById('dev-download-form');
var downloadStatus = document.getElementById('dev-download-status');

var CHOOSE = 'Choose what the download has in place of the contact form.';
var FORM_IS_KEPT =
  'The contact form is in it, and works only on a server with ImpressPress. For other hosting \
your user downloads it on the workspace page, where they choose what replaces it.';

// Where the form is in the site (`ExportForm`). Shows the question when a page
// has it.
async function findForm() {
  var form = await json(await api.get('/b/dev/api/export/form'));
  formChoice.hidden = form.pages.length === 0;
  return form;
}

// The body of the export that was chosen, or `null` while nothing is.
function chosenForm() {
  if (formMail.checked) {
    return { form: 'mail', mail: formAddress.value };
  }
  if (formLeaveOut.checked) {
    return { form: 'leave_out' };
  }
  return formKeep.checked ? { form: 'keep' } : null;
}

function sayOfAddress(words) {
  formAddressError.textContent = words;
  formAddress.setAttribute('aria-invalid', String(words !== ''));
}

// What to look at in the pages, once the download is on its way.
function lookAt(form, request) {
  if (request && request.form === 'keep') {
    return '';
  }
  var stays = form.stays.length
    ? ' The contact form is still in ' + form.stays.join(', ') + ', because its end is missing there or the page is not saved as UTF-8.'
    : '';
  if (!form.look_at.length) {
    return stays && !request
      ? stays + ' It works only with ImpressPress behind the site.'
      : stays;
  }
  var pages = form.look_at.join(', ');
  var one = form.look_at.length === 1;
  if (request) {
    return (
      stays + ' Look at ' + pages + ': ' + (one ? 'it' : 'they') + ' may still speak of the form.'
    );
  }
  return (
    stays + ' Look at ' + pages + ': ' + (one ? 'it' : 'they') +
    ' may lead to the contact form, which works only with ImpressPress behind the site.'
  );
}

// The person's download. It says beside the button how it went.
async function downloadSite() {
  sayOfAddress('');
  downloadStatus.textContent = 'Preparing the download…';
  try {
    // Asked again: a page can have got the form a moment ago.
    var form = await findForm();
    var request = form.pages.length ? chosenForm() : null;
    if (form.pages.length && !request) {
      downloadStatus.textContent = CHOOSE;
      return;
    }
    await exportSite(request);
    downloadStatus.textContent = 'The download has started.' + lookAt(form, request);
  } catch (error) {
    logError(error);
    if (error.refusal && error.refusal.error === 'InvalidArgument') {
      downloadStatus.textContent = '';
      sayOfAddress(error.refusal.message);
      formAddress.focus();
      return;
    }
    downloadStatus.textContent =
      'The download did not work: ' +
      (error.status === 401
        ? 'you are signed out.'
        : refusalMessage(error.refusal, 'something went wrong. Try again.'));
  } finally {
    // The button lost it while it could not be pressed.
    if (document.activeElement === document.body) {
      exportButton.focus();
    }
  }
}

if (formChoice) {
  // The key of a phone's keyboard that sends a form.
  downloadForm.addEventListener('submit', function (event) {
    event.preventDefault();
    if (!exportButton.disabled) {
      downloadSite();
    }
  });
  // What was said is about the choice before this one.
  formChoice.addEventListener('input', function () {
    sayOfAddress('');
    downloadStatus.textContent = '';
  });
}

function registerExportTool(words) {
  return registerPageTool({
    name: 'dev_export',
    description:
      'Export the current site as a runnable static bundle (zip) and hand it to the browser as \
a download: the runtime, the site files, compiled blocks and their source, and a data snapshot of \
the catalog (products with their groups, types, templates and versions; offers with their components \
and variables; checkout presets), roles and permissions, non-sensitive settings, and the user \
accounts with their password hashes and role grants. Because of those hashes, do not publish or \
share the bundle where you would not share a password database. \
Serve the unzipped folder over http to view it: each visitor runs a copy of their own, and no order \
or message reaches the owner. Returns what the bundle contains; use \
dev_export_manifest to see that without downloading.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    outputSchema: {
      type: 'object',
      properties: {
        generation_id: { type: 'string' },
        files: { type: 'array' },
        total_bytes: { type: 'integer' },
        shell_files: { type: 'integer' },
        site_files: { type: 'integer' },
        blocks: { type: 'integer' },
        tables: { type: 'object' },
        contact_form: { type: 'string' }
      },
      required: ['generation_id', 'files', 'total_bytes']
    },
    execute: async function () {
      try {
        var form = formChoice ? await findForm() : null;
        var report = await exportSite();
        var ofForm = form && (form.pages.length ? FORM_IS_KEPT : lookAt(form, null).trim());
        if (ofForm) {
          report = Object.assign({}, report, { contact_form: ofForm });
        }
        return {
          content: [{ type: 'text', text: JSON.stringify(report) }],
          structuredContent: report
        };
      } catch (error) {
        // Everything here is a failure of the machinery — nothing published
        // yet, a shell the runtime could not read, a download the browser
        // refused. None of them is an answer ABOUT the site, so all of them
        // are `isError` rather than a result with diagnostics (the split
        // `dev_compile_block` makes for the same reason).
        logError(error);
        return {
          isError: true,
          content: [
            {
              type: 'text',
              text: 'dev_export: ' + (error && error.message ? error.message : String(error))
            }
          ]
        };
      }
    }
  }, words);
}


// The button runs the same function on the same block, and reports the same
// way: the panel is the human's copy of what the agent would have been told.
async function compileSelected() {
  // `updateCompileButton` keeps the button disabled unless there is both a
  // toolchain and a block, so this is unreachable through the UI — it is here
  // so that case is logged as what it is, rather than thrown by
  // `compileBlock`'s empty-name refusal.
  var name = compileSelect.value;
  if (!name) {
    log('nothing to compile: the workspace has no blocks');
    return;
  }
  await compileBlock(name);
}

// ---- the page's buttons ---------------------------------------------------

// Every button on the page declares its verb (`data-action="dev-…"`, written
// by `page.rs` through `components::Action`), and this one listener runs it —
// the delegated-action rule in `ui/assets/chrome.js`. A verb that is not this
// page's falls through: chrome's own listener sees the same clicks. A
// disabled button fires no click, so Run, Save, Compile and Export do nothing
// until the code above enables them.
var DEV_ACTIONS = {
  'dev-console-run': function () {
    return runConsoleTool();
  },
  'dev-new-file': function () {
    return create();
  },
  'dev-save': function () {
    return save();
  },
  'dev-delete': function () {
    return remove();
  },
  'dev-compile': function () {
    return compileSelected();
  },
  'dev-export': function () {
    return formChoice ? downloadSite() : exportSite();
  },
  'dev-refresh-tools': function () {
    log('refreshing site tools');
    refreshSiteTools();
  }
};

document.addEventListener('click', function (event) {
  if (!(event.target instanceof Element)) return;
  var control = event.target.closest('[data-action]');
  if (!control) return;
  var verb = control.getAttribute('data-action');
  if (!Object.prototype.hasOwnProperty.call(DEV_ACTIONS, verb)) return;
  Promise.resolve()
    .then(DEV_ACTIONS[verb])
    .catch(logError);
});

// ---- first paint ----------------------------------------------------------

// An address can name a pane, as the bar's Download does. The browser went
// there before the panes above it were filled and pushed it down, so the page
// goes there once more when they are.
function showNamedPane() {
  var pane = window.location.hash && document.getElementById(window.location.hash.slice(1));
  if (pane) {
    pane.scrollIntoView();
  }
}

Promise.all([toolsShown, loadFiles().catch(logError)]).then(showNamedPane);
api.get('/b/dev/api/status').then(json).then(observe).catch(logError);
// The adapter is imported ahead of this file only in a sandbox that compiles
// blocks (`assets.rs`). In one that does not, the name does not exist and
// there is no toolchain to ask the host for.
if (typeof BrowserRustCompiler !== 'undefined') {
  discoverCompiler().catch(logError);
}
