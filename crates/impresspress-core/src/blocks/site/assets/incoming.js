// Pages that the tab which opened this one hands over: the sandbox they were
// made in. Nothing that comes this way is believed, only taken in: the owner
// sees what it changes, and the site holds it to its rules.
//
// Each message is `{type: 'impresspress-site:<what>', protocol: 1, ...}`.
// This page says:
//
// - `ready` with `round`: it asks for pages, once a second until some come. A
//   sandbox answers a round once, however many of these it finds, because a
//   tab that slept finds all of them when it wakes.
// - `received`: a set of pages came.
// - `published` with `version`: that is the version which is online now, and
//   which the pages of this sandbox may start from. It is said when they were
//   published, and also when the owner took a version back.
//
// The sandbox says:
//
// - `files` with `round`, `base` and `files`: pages, each `{path, bytes}`.
//   `round` is the one that this answers, or `null` when nobody asked. `base`
//   is the version they were made from, or `null` for a site of its own.

const PROTOCOL = 1;
const MS_BETWEEN = 1000;
const TIMES = 60;

/** Say `what` to the tab that opened this one, if it is at `address`. */
export function tell(window, address, what, more = {}) {
  const message = { type: `impresspress-site:${what}`, protocol: PROTOCOL, ...more };
  window.opener?.postMessage(message, address);
}

function isFiles(message) {
  return (
    message?.type === 'impresspress-site:files' &&
    message.protocol === PROTOCOL &&
    (message.base === null || (Number.isSafeInteger(message.base) && message.base >= 0)) &&
    Array.isArray(message.files) &&
    message.files.every(
      (file) => typeof file?.path === 'string' && file.bytes instanceof ArrayBuffer,
    )
  );
}

/**
 * Take files from the tab that opened this one, as long as this page is open,
 * and only while that tab is at one of `addresses`. One set is taken for each
 * round of asking, and any that nobody asked for.
 *
 * `onFiles` gets `{from, base, files: [{path, bytes}]}` each time some come.
 * What this returns asks for them, every second for a minute. Then it calls
 * `onSilence`, and at once when there is no such tab.
 */
export function takeFiles({ window, addresses, onFiles, onSilence }) {
  let timer;
  // The round that is not answered yet.
  let open = null;

  window.addEventListener('message', ({ source, origin, data }) => {
    // A tab that is closed meanwhile has no `source`, and this one no `opener`.
    if (!source || source !== window.opener) return;
    if (!addresses.includes(origin) || !isFiles(data)) return;
    if (data.round !== null && data.round !== open) return;
    if (data.round !== null) open = null;
    window.clearTimeout(timer);
    tell(window, origin, 'received');
    return onFiles({ from: origin, base: data.base, files: data.files });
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
