// "Change this site" on the page of the site's owner: the pages that are online go
// to the browser workspace, which opens in a tab of its own. There the owner
// changes them, and from there the change comes back like all new pages
// (`pages.js`). `ui/assets/incoming.js` is the other side, and says what each
// message is.
//
// Only what is online goes over, which everybody can read: no message of a
// visitor, and no pages that wait here. It goes to the first address that the
// site takes pages from, and only when a page there asks. A round is answered
// once.

import { amountOf } from './unzip.js';
import { many, sizeOf } from './words.js';

const PROTOCOL = 1;

/** The names of the two tabs, so that a second press uses the same ones. */
const WORKSPACE = 'impresspress-build';
const SITE = 'impresspress-site';

/** How many files are read at a time. */
const AT_ONCE = 8;

export const OPENED =
  'Your site opens in another tab. Go on there, and keep this tab open until it has arrived.';
const ARRIVED =
  'Go on in the other tab. What is online stays as it is until you publish the change.';
const BLOCKED =
  'Your browser did not open the tab. Allow pop-up windows for this page and press again.';
const UNREAD =
  'Your site could not be read, so it did not get to the other tab. Check your connection and ' +
  'press "Change this site" again.';

/**
 * The part of the page that hands the site out. `page` is what it needs of the
 * rest: `site.js` has each of these functions.
 */
export function changeElsewhere(page) {
  const { window } = page;
  const { addresses, room } = window.document.getElementById('sandboxes').dataset;
  const [address] = addresses.split(/\s+/).filter(Boolean);
  const answered = new Set();
  // What was read at the press. A phone can stop this page right after it, and
  // then it is here for the first answer, unless something else went online since.
  // Any other reads it anew.
  let atThePress = null;

  /** Why `files` do not fit into a browser, or nothing. */
  function whyNot(files) {
    const limits = JSON.parse(room);
    const bytes = files.reduce((sum, { size }) => sum + size, 0);
    const fits =
      files.length <= limits.max_files &&
      bytes <= limits.max_site_bytes &&
      files.every(({ size }) => size <= limits.max_file_bytes);
    if (fits) return '';
    return (
      `Your site is too large to change in a browser: it has ${many(files.length, 'file', 'files')}, ` +
      `and there is room for at most ${amountOf(limits)}, and for ${sizeOf(limits.max_file_bytes)} ` +
      'in one of them. Press "Download the site", change it on your computer, and bring it back ' +
      'with "Open a zip".'
    );
  }

  /** What is online, whole. It throws the status of an answer that is none. */
  async function read() {
    const answer = await window.fetch('/b/site/api/versions', { method: 'GET' });
    if (answer.status !== 200) throw answer.status;
    const { live } = await answer.json();
    const files = [];
    for (let at = 0; at < live.files.length; at += AT_ONCE) {
      const some = live.files.slice(at, at + AT_ONCE).map(async ({ path, sha256 }) => {
        const { status, bytes } = await page.read(sha256);
        if (!bytes) throw status;
        return { path, bytes };
      });
      files.push(...(await Promise.all(some)));
    }
    return { base: live.number, published_at: live.published_at, files };
  }

  /**
   * Open the workspace for the site whose version `live` is online. It has to be
   * called in a press on a button. Answers what to say, and whether it `isOpen`.
   */
  function open(live) {
    const reason = whyNot(live.files);
    if (reason) return { isOpen: false, says: reason };
    // The workspace opens this page again to publish the change, and finds the
    // tab by this name.
    window.name = SITE;
    const tab = window.open(`${address}/b/dev/enter?to=change`, WORKSPACE);
    if (!tab) return { isOpen: false, says: BLOCKED };
    // The tab of an earlier press can be behind this one.
    tab.focus();
    atThePress = read();
    // It is said when the workspace asks.
    atThePress.catch(() => {});
    return { isOpen: true, says: OPENED };
  }

  function say(text) {
    if (page.state() === 'open') page.say(text);
  }

  async function answer(source, round) {
    // Somebody who signs in again goes on with the next question.
    if (!page.isSignedIn() || answered.has(round)) return;
    answered.add(round);
    let handed;
    try {
      handed = await (atThePress ?? read());
    } catch (status) {
      if (status !== 401) return say(UNREAD);
      answered.delete(round);
      // A change on its way hears that itself.
      return page.isSending() ? undefined : page.signedOut();
    } finally {
      atThePress = null;
    }
    const message = { type: 'impresspress-site:files', protocol: PROTOCOL, round, ...handed };
    source.postMessage(message, address);
  }

  /** Answer the workspace from now on, also when this page was loaded again. */
  function listen() {
    window.addEventListener('message', ({ source, origin, data }) => {
      if (!source || origin !== address || data?.protocol !== PROTOCOL) return;
      if (data.type === 'impresspress-site:ready') return answer(source, data.round);
      if (data.type === 'impresspress-site:received') say(ARRIVED);
    });
  }

  /** Read anew for the next answer: what was read may be online no more. */
  function forget() {
    atThePress = null;
  }

  return { open, listen, forget };
}
