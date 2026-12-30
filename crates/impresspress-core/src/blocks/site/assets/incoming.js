// Pages that the tab which opened this one hands over: the sandbox they were
// made in. Nothing that comes this way is believed, only taken in: the owner
// sees what it changes, and the site holds it to its rules.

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
 * and only while that tab is at one of `addresses`.
 *
 * `onFiles` gets `{from, base, files: [{path, bytes}]}` each time some come.
 * What this returns asks for them, every second for a minute. Then it calls
 * `onSilence`, and at once when there is no such tab.
 */
export function takeFiles({ window, addresses, onFiles, onSilence }) {
  let timer;

  window.addEventListener('message', ({ source, origin, data }) => {
    // A tab that is closed meanwhile has no `source`, and this one no `opener`.
    if (!source || source !== window.opener) return;
    if (!addresses.includes(origin) || !isFiles(data)) return;
    window.clearTimeout(timer);
    tell(window, origin, 'received');
    return onFiles({ from: origin, base: data.base, files: data.files });
  });

  return function ask() {
    window.clearTimeout(timer);
    let times = 0;
    const askOnce = () => {
      if (!window.opener || times === TIMES) return onSilence();
      times += 1;
      for (const address of addresses) tell(window, address, 'ready');
      timer = window.setTimeout(askOnce, MS_BETWEEN);
    };
    askOnce();
  };
}
