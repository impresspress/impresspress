// Pages that the tab which opened this one hands over. They go both ways: from
// the sandbox they were made in to a site (`blocks/site/assets/site.js`), and from
// a site that is online to a sandbox, to change it there
// (`blocks/dev/assets/change.js`). Nothing that comes this way is believed, only
// taken in: whoever sits there is asked first, and the rules hold for it.
//
// Each message is `{type: 'impresspress-site:<what>', protocol: 1, ...}`.
// The page that takes them says:
//
// - `ready` with `round`: it asks for pages, once a second until some come. The
//   other side answers a round once, however many of these it finds, because a
//   tab that slept finds all of them when it wakes.
// - `received`: a set of pages came.
// - `published` with `round`, `version` and `published_at`: the pages that came in
//   that round are online as that version, and the next ones of the sandbox start
//   from it. An undo is not told, because it can bring back pages that the sandbox
//   never had. Only a site says it.
//
// The page that hands them over says:
//
// - `files` with `round`, `base`, `published_at` and `files`: pages, each
//   `{path, bytes}`. `round` is the one that this answers, or `null` when nobody
//   asked. `base` is the version they were made from, or the one that they are,
//   and `published_at` what the site said of when that went online: a site that was
//   put back from a copy gives a number twice. Both are `null` for a site that is
//   not online.

const PROTOCOL = 1;
const MS_BETWEEN = 1000;
const TIMES = 60;

/** Say `what` to the tab that opened this one, if it is at `address`, `*` for any. */
export function tell(window, address, what, more = {}) {
  const message = { type: `impresspress-site:${what}`, protocol: PROTOCOL, ...more };
  window.opener?.postMessage(message, address);
}

function isFiles(message) {
  return (
    message?.type === 'impresspress-site:files' &&
    message.protocol === PROTOCOL &&
    (message.base === null
      ? message.published_at === null
      : Number.isSafeInteger(message.base) &&
        message.base >= 0 &&
        typeof message.published_at === 'string') &&
    Array.isArray(message.files) &&
    message.files.every(
      (file) => typeof file?.path === 'string' && file.bytes instanceof ArrayBuffer,
    )
  );
}

/**
 * Take files from the tab that opened this one, as long as this page is open,
 * and only while that tab is at one of `addresses`. One set is taken for each
 * round of asking, and any that nobody asked for. Where any site may hand some
 * over, `addresses` is `['*']` and `accepts(origin, message)` says which are taken.
 *
 * `onFiles` gets `{from, round, base, published_at, files}` each time some come.
 * What this returns asks for them, every second for a minute. Then it calls
 * `onSilence`, and at once when there is no such tab.
 */
export function takeFiles({
  window,
  addresses,
  accepts = (origin) => addresses.includes(origin),
  onFiles,
  onSilence,
}) {
  let timer;
  // The round that is not answered yet.
  let open = null;

  window.addEventListener('message', ({ source, origin, data }) => {
    // A tab that is closed meanwhile has no `source`, and this one no `opener`.
    if (!source || source !== window.opener) return;
    if (!isFiles(data) || !accepts(origin, data)) return;
    if (data.round !== null && data.round !== open) return;
    if (data.round !== null) open = null;
    window.clearTimeout(timer);
    tell(window, origin, 'received');
    const { round, base, published_at, files } = data;
    return onFiles({ from: origin, round, base, published_at, files });
  });

  return function ask() {
    window.clearTimeout(timer);
    // Another one than before this page was loaded again, too.
    const [round] = crypto.getRandomValues(new Uint32Array(1));
    open = round;
    let times = 0;
    const askOnce = () => {
      if (!window.opener || times === TIMES) return onSilence();
      times += 1;
      for (const address of addresses) tell(window, address, 'ready', { round });
      timer = window.setTimeout(askOnce, MS_BETWEEN);
    };
    askOnce();
  };
}
