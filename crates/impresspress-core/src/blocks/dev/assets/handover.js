// Hands the pages of this site over to a site of somebody's own, in the tab
// where that site is open. `blocks/site/assets/incoming.js` is the other side,
// and says what each message is.
//
// The files go to exactly one address, and only when a page there asks. It asks
// again and again with the number of a round. A round is answered once, however
// many of these a tab finds that slept meanwhile.

import { siteAddress } from './address.js';
import { canReadZips } from './unzip.js';

const PROTOCOL = 1;
const MS_UNTIL_SILENT = 20_000;

/** The name of the tab, so that a second press uses the same one. */
const TAB = 'impresspress-site';

/**
 * Hand over what `files()` gives, a promise of `[{path, bytes}]`, to the site at
 * `address`, whenever it asks from now on.
 *
 * `onState` is told what became of it, by one of these names:
 *
 * - `old`: this browser cannot read the files, and no tab was opened.
 * - `blocked`: the browser opened no tab.
 * - `waiting`: the tab is open, and nothing has arrived there yet.
 * - `silent`: nobody asked for a while.
 * - `elsewhere` with `{address, isOurs}`: a site at another address asks. `isOurs`
 *   says that it is in the tab that `open` opened. After this page was loaded
 *   again nobody can tell that: it can be any page that this tab opened.
 * - `unread`: the files could not be read, so nothing was handed over.
 * - `arrived`: the site has them.
 * - `published`: they are online.
 *
 * `open` opens the site, and has to be called in a press on a button. Without
 * it, a site is answered that this page opened before it was loaded again.
 */
export function handOver({ window, address, files, onState }) {
  const answered = new Set();
  let tab = null;
  // The files as they were at the press. A phone can stop this page right after
  // it, and then they are here for the first answer. Any other gets them anew.
  let read = null;
  let state = '';
  let timer;
  let isStopped = false;

  function say(name, detail) {
    if (isStopped) return;
    window.clearTimeout(timer);
    state = name;
    onState(name, detail);
  }

  function wait() {
    say('waiting');
    timer = window.setTimeout(() => say('silent'), MS_UNTIL_SILENT);
  }

  function open() {
    if (!canReadZips()) return say('old');
    tab = window.open(`${address}/b/site`, TAB);
    if (!tab) return say('blocked');
    // The tab of an earlier press can be behind this one.
    tab.focus();
    read = files();
    // It is said when the site asks for them.
    read.catch(() => {});
    wait();
  }

  async function answer(source, round) {
    answered.add(round);
    if (!['arrived', 'published'].includes(state)) say('waiting');
    let pages;
    try {
      pages = await (read ?? files());
    } catch {
      return say('unread');
    } finally {
      read = null;
    }
    if (isStopped) return;
    // No version of the site: these pages are a site of their own.
    const message = { protocol: PROTOCOL, round, base: null, files: pages };
    source.postMessage({ type: 'impresspress-site:files', ...message }, address);
  }

  function hear({ source, origin, data }) {
    if (!source || data?.protocol !== PROTOCOL) return;
    const isAsked = data.type === 'impresspress-site:ready';
    if (origin !== address) {
      const isUsable = siteAddress(origin, window.location.origin).address === origin;
      const isLookedFor = ['waiting', 'silent'].includes(state);
      const isOurs = source === tab;
      // The page that opened this one is none that was opened here.
      const isPossible = tab ? isOurs : source !== window.opener;
      if (isAsked && isPossible && isUsable && isLookedFor) {
        say('elsewhere', { address: origin, isOurs });
      }
    } else if (isAsked) {
      if (!answered.has(data.round)) return answer(source, data.round);
    } else if (data.type === 'impresspress-site:received') {
      say('arrived');
    } else if (data.type === 'impresspress-site:published') {
      say('published');
    }
  }

  window.addEventListener('message', hear);
  return {
    open,
    wait,
    stop() {
      isStopped = true;
      window.clearTimeout(timer);
      window.removeEventListener('message', hear);
    },
  };
}
