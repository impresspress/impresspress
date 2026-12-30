// The page of the site's owner, at /b/site. `page.rs` has a <template> for each
// state of it; this shows the one that fits, and sends what is filled in.
//
// A key or a code is in this script and on the page, and in the body of the one
// request that needs it. It is never in an address that is sent, nor stored.
//
// The files of new pages are in this script only, until the owner publishes
// them. When the page is loaded again, it asks the sandbox for them again.

import { listOf, sendMissing } from './changes.js';
import { takeFiles, tell } from './incoming.js';
import { fingerprint, make } from './secrets.js';

const HERE = '/b/site';
const NO_ANSWER = 'The site did not answer. Please check your connection and try again.';
const NOT_TAKEN = 'The site did not take this. Please close this page and open it again.';
const NOT_THIS_KEY = 'That is not the key of this site.';
const KEY_SET = 'The key you saved is set. It opens your site.';
const KEY_NOT_SET = 'The key you just saw was not set. If you saved it, delete it.';
const KEY_REPLACED = 'The key was replaced. You can delete the old one now.';
const MAY_BE_REPLACED =
  'The site did not answer, so the key may already be replaced. Keep both keys';
const KEY_NOT_REPLACED =
  'The key was not replaced. Keep the old one. If you saved the new one, delete it.';
const SIGNED_OUT = 'You were signed out in the meantime.';
const DID_NOT_ANSWER = 'The site did not answer before. This page shows what is online now.';
const CHANGED_MEANWHILE =
  'The site was changed in the meantime. Look again at what is online now, and then decide.';

const WAITING = 'Waiting for the pages from the sandbox.';
const SILENCE =
  'The sandbox did not answer. Go back to its tab once, then return here. If its tab is ' +
  'closed, open the sandbox again and start from there.';
const PAGES_ARE_ONLINE = 'Nothing changed: these pages are already online.';
const MAY_BE_ONLINE =
  'The site did not answer, so the new pages may already be online. Press "Publish" again: ' +
  'nothing is published twice.';
const GO_ON =
  'The site did not answer. The new pages are still here. Check your connection and press ' +
  '"Publish" again: it goes on with the files that are missing.';
const NOT_KEPT =
  'The site did not keep all of the files. Please wait a minute and press "Publish" again.';
const NO_ROOM =
  'There is no room for these pages where your site runs. Make some room there, and then press ' +
  '"Publish" again. Your site stays as it is.';
const MAY_BE_BACK =
  'The site did not answer, so the version may already be back online. Press "Put it back ' +
  'online" again: it goes back only once.';

/** What to say when nothing can be undone. */
const NOT_UNDONE = {
  damaged:
    'The versions before this one are damaged and cannot come back. Your site stays as it is.',
  nothing_to_undo: 'There is no earlier version to go back to. Your site stays as it is.',
  outdated: CHANGED_MEANWHILE,
};

/** How often files are sent that the site says are still missing. */
const ROUNDS = 3;

/** In the tab's own storage while there are pages that are not online yet. */
const HAS_PAGES = 'impresspress-site:has-pages';

const REFUSED_LINK = {
  code_used:
    'This link was already used, and it works only once. Open your site with the key you saved ' +
    'then. If it was not you who used it, make a fresh link: see "I lost the key".',
  wrong: 'This link is not for this site, or a newer one was made. Open the newest link you have.',
  damaged: 'A part of this link is missing. Copy the whole link and open it again.',
};

/**
 * The one-time code that the address brought, behind its `#`. It leaves the
 * address before anything else happens, and with it the history of the tab.
 */
export function takeCode({ location, history }) {
  const code = location.hash.slice(1).trim().toLowerCase();
  if (!code.startsWith('code_')) return null;
  history.replaceState(null, '', location.pathname + location.search);
  return code;
}

/** Whether the site answered, so that it is known what became of a request. */
function isAnswer(status) {
  return status > 0 && status < 500;
}

/** What to say when a request came to nothing for no reason of the person's. */
function problem(status) {
  return isAnswer(status) ? NOT_TAKEN : NO_ANSWER;
}

/** What one version of a site is, in a sentence. */
export function describe(live) {
  if (!live) return 'Nothing is online yet.';
  const bytes = live.files.reduce((sum, file) => sum + file.size, 0);
  const size =
    bytes < 1024 * 1024
      ? `${Math.max(1, Math.round(bytes / 1024))} KB`
      : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  const files = live.files.length === 1 ? '1 file' : `${live.files.length} files`;
  return `Online since ${dateOf(live)}: ${files}, ${size}.`;
}

function dateOf(version) {
  return new Date(version.published_at).toLocaleString('en-GB', {
    dateStyle: 'long',
    timeStyle: 'short',
  });
}

function published(number) {
  return `Published. This is version ${number}.`;
}

/** `files` as the site is told of them, without their content. */
function entries(files) {
  return files.map(({ path, sha256, size }) => ({ path, sha256, size }));
}

function areSame(some, others) {
  return JSON.stringify(entries(some)) === JSON.stringify(entries(others));
}

export async function start(window) {
  const { document, navigator, location } = window;
  let code = takeCode(window);

  const page = document.getElementById('page');
  const find = (selector) => page.querySelector(selector);
  const all = (selector) => page.querySelectorAll(selector);
  /** What a button with this `data-do` does. */
  const actions = {
    open,
    enter,
    lost: () => lost('lost'),
    lostLink: () => lost('lostLink'),
    replace,
    leave,
    undo: () => undo(online),
    drop,
  };
  // Counts what moves the page on: an answer to something asked before that
  // has nothing to say any more.
  let turn = 0;
  let isFirst = true;
  // What came of the last change. It is kept until the page has shown it and
  // the site has answered.
  let news = '';
  // While a change is on its way, a link that is opened waits for its outcome.
  let isSending = false;
  let linkWaits = false;
  // The state that is shown.
  let state = '';
  // What the site said last about what is online.
  let online = null;
  // The new pages, until they are online or dropped: where they are from, the
  // version they were made from, their files, and whether they may be online
  // already because an answer got lost.
  let pages = null;
  let arrivals = 0;
  // Those that the page shows, which others may have followed since.
  let shownPages = null;
  // What is said about pages while there are none.
  let expected = '';

  // The link can be opened in a tab that shows this page. That loads nothing.
  window.addEventListener('hashchange', () => {
    const brought = takeCode(window);
    if (!brought) return;
    code = brought;
    linkWaits = isSending;
    if (!isSending) return open();
  });
  if (window.isSecureContext) expectPages();
  await open();

  /** Show the state `name`. */
  function show(name) {
    turn += 1;
    state = name;
    page.replaceChildren(document.getElementById(`state-${name}`).content.cloneNode(true));
    const heading = find('h1');
    document.title = heading.textContent;
    // So that somebody who does not see the page hears where they are.
    if (!isFirst) heading.focus();
    isFirst = false;
    const address = find('#address');
    if (address) address.value = location.host;
    for (const button of all('[data-do]')) {
      button.addEventListener('click', () => actions[button.dataset.do]());
    }
    for (const button of all('[data-copies]')) {
      button.addEventListener('click', () => copy(find(`#${button.dataset.copies}`)));
    }
    if (find('[data-pages]')) showExpected();
    if (news) say(news);
    if (name !== 'failed' && !linkWaits) news = '';
  }

  function say(text) {
    find('#says').textContent = text;
  }

  /** Say why a change came to nothing, also when a link moves the page on now. */
  function explain(text) {
    say(text);
    if (linkWaits) news = text;
  }

  async function copy(field) {
    try {
      await navigator.clipboard.writeText(field.value);
      say('Copied.');
    } catch {
      field.focus();
      field.select();
      say('Your browser did not let this page copy. The text is selected: copy it yourself.');
    }
  }

  /**
   * Send a request to the site: its status, and what it says. The status is 0
   * without an answer, and `null` when the page went on in the meantime.
   * `body` is the content of a file, or it is sent as JSON.
   */
  async function ask(method, name, body) {
    const mine = turn;
    const isFile = body instanceof ArrayBuffer;
    let answer;
    try {
      const sent = await window.fetch(`${HERE}/api/${name}`, {
        method,
        headers: body && {
          'Content-Type': isFile ? 'application/octet-stream' : 'application/json',
        },
        body: isFile ? body : body && JSON.stringify(body),
      });
      const isJson = (sent.headers.get('Content-Type') ?? '').startsWith('application/json');
      answer = { status: sent.status, says: isJson ? await sent.json() : {} };
    } catch {
      answer = { status: 0, says: {} };
    }
    return mine === turn ? answer : { status: null, says: {} };
  }

  /**
   * Do `send`, which asks the site for a change, one at a time. Until its
   * outcome is shown nothing else moves the page on. `send` gives `false` when
   * the outcome is not known; then a link that waits goes on waiting.
   */
  async function change(send) {
    if (isSending) return;
    isSending = true;
    turn += 1;
    enableButtons(false);
    say('One moment…');
    const isKnown = (await send()) !== false;
    enableButtons(true);
    isSending = false;
    if (linkWaits && isKnown) await open();
    // Pages that came when this was as good as done.
    else if (state === 'open' && pages) await open();
  }

  function enableButtons(isEnabled) {
    for (const button of all('[data-do], [data-copies]')) button.disabled = !isEnabled;
  }

  /** Do `send` when the form is sent. */
  function whenSent(send) {
    const button = find('form button[type=submit]');
    find('form').addEventListener('submit', async (event) => {
      event.preventDefault();
      if (button.disabled) return;
      await change(async () => {
        button.setAttribute('aria-disabled', 'true');
        const isKnown = await send();
        button.removeAttribute('aria-disabled');
        return isKnown;
      });
    });
  }

  /** Show a new key, and let the form be sent once it is saved. */
  function offerKey() {
    const field = find('#new');
    field.value = make('site_');
    field.type = 'text';
    const tick = find('#saved');
    const button = find('form button[type=submit]');
    tick.addEventListener('change', () => {
      button.disabled = !tick.checked;
    });
    return field;
  }

  /** Set the key in `field`, with a code or the current key. */
  async function setKey(field, authority) {
    field.type = 'password';
    const answer = await ask('POST', 'key', { ...authority, key: field.value });
    if (answer.status !== 204) field.type = 'text';
    return answer;
  }

  function keyIsWrong() {
    const field = find('#current');
    field.setAttribute('aria-invalid', 'true');
    field.focus();
    field.select();
    say(NOT_THIS_KEY);
  }

  /** The state that fits: with a code, signed in, or neither. */
  async function open() {
    turn += 1;
    linkWaits = false;
    if (!window.isSecureContext) return show('insecure');
    if (code) return openLink(code);
    const { status, says } = await ask('GET', 'state');
    if (status === null) return;
    if (status !== 200) return show('failed');
    if (says.signed_in) return showSite();
    if (says.key_set) return enter();
    show('waiting');
  }

  /** Show a key only when the site says that one can be made with this code. */
  async function openLink(mine) {
    if (!/^code_[0-9a-z]{32}$/.test(mine)) return refuseLink(mine, 'damaged');
    const { status, says } = await ask('POST', 'code', { code: mine });
    if (status === null) return;
    if (says.error in REFUSED_LINK) return refuseLink(mine, says.error);
    if (status !== 204) return show('failed');
    show('make');
    const field = offerKey();
    whenSent(async () => {
      const { status, says } = await setKey(field, { code: mine });
      if (status === 204) {
        news = KEY_SET;
        forget(mine);
        return open();
      }
      if (says.error in REFUSED_LINK) {
        news = KEY_NOT_SET;
        return refuseLink(mine, says.error);
      }
      say(problem(status));
      if (linkWaits && isAnswer(status)) news = KEY_NOT_SET;
      return isAnswer(status);
    });
  }

  /** This code is done with. Another that came meanwhile is not. */
  function forget(mine) {
    if (code === mine) code = null;
  }

  function refuseLink(mine, why) {
    forget(mine);
    show('refused');
    find('[data-why]').textContent = REFUSED_LINK[why];
  }

  function enter() {
    show('enter');
    const field = find('#current');
    whenSent(async () => {
      field.removeAttribute('aria-invalid');
      const { status } = await ask('POST', 'session', { key: field.value });
      if (status === 204) return open();
      if (status === 401) return keyIsWrong();
      say(problem(status));
    });
  }

  /** The way back in: `name` says whether the key is lost or the first link. */
  async function lost(name) {
    const mine = (turn += 1);
    const fresh = make('code_');
    const value = await fingerprint(fresh);
    if (mine !== turn) return;
    show(name);
    find('#link').value = `${location.origin}${HERE}#${fresh}`;
    find('#value').value = value;
  }

  async function showSite() {
    const { status, says } = await ask('GET', 'versions');
    if (status === null) return;
    if (status === 401) return enter();
    if (status !== 200) return show('failed');
    online = says;
    if (pages) return showPages(pages, says.live);
    show('open');
    find('[data-live]').textContent = describe(says.live);
    if (!says.live) find('[data-look]').remove();
    if (!says.undo_to) find('[data-do=undo]').remove();
  }

  /** Ask the sandbox for its pages, if this tab has or had to do with one. */
  function expectPages() {
    const { addresses } = document.getElementById('sandboxes').dataset;
    const ask = takeFiles({
      window,
      addresses: addresses.split(/\s+/).filter(Boolean),
      onFiles: receive,
      onSilence: () => expect(SILENCE),
    });
    const askAgain = () => {
      if (expected !== SILENCE || !window.opener) return;
      if (document.visibilityState !== 'visible') return;
      expect(WAITING);
      ask();
    };
    // A phone may have stopped the sandbox's tab until somebody goes there.
    document.addEventListener('visibilitychange', askAgain);
    window.addEventListener('focus', askAgain);
    if (!window.opener && !window.sessionStorage.getItem(HAS_PAGES)) return;
    expected = WAITING;
    ask();
  }

  function expect(text) {
    expected = text;
    if (find('[data-pages]')) showExpected();
  }

  function showExpected() {
    const note = find('[data-pages]');
    note.textContent = pages
      ? `New pages from ${pages.from} are here. Open your site to see what changes.`
      : expected;
    note.hidden = !note.textContent;
  }

  /** Keep the pages that came. Those that are being published stay the same. */
  async function receive({ from, base, files }) {
    const mine = (arrivals += 1);
    expected = '';
    const list = await listOf(files);
    if (mine !== arrivals) return;
    // The sandbox may answer each time it was asked.
    if (pages && from === pages.from && base === pages.base && areSame(list, pages.files)) return;
    pages = { from, base, files: list, mayBeOnline: false };
    window.sessionStorage.setItem(HAS_PAGES, 'yes');
    if (state === 'enter') return showExpected();
    if (isSending) return;
    // Anywhere else the owner is busy, and sees them afterwards.
    if (['', 'open', 'changes', 'cannot'].includes(state)) return open();
  }

  /** These pages are done with. Others that came meanwhile are not. */
  function forgetPages(mine) {
    if (pages !== mine) return;
    pages = null;
    window.sessionStorage.removeItem(HAS_PAGES);
  }

  /** These pages are what the version `number` has. */
  function areOnline(mine, number, text) {
    news = text;
    tell(window, mine.from, 'published', { version: number });
    forgetPages(mine);
    return showSite();
  }

  /** What `mine` would change, or why it cannot be published. */
  async function showPages(mine, live) {
    const { status, says: check } = await ask('POST', 'check', { files: entries(mine.files) });
    if (status === null) return;
    if (status === 401) return enter();
    if (status !== 200) return show('failed');
    if (pages !== mine || check.live !== (live?.number ?? 0)) return showSite();

    shownPages = mine;
    if (check.refused.length > 0) {
      return showWhyNot(mine, {
        why: 'They break rules of your site:',
        refused: check.refused,
        next: 'Put this right in the sandbox, and send the pages from there again.',
      });
    }
    const isSame = [check.added, check.changed, check.removed].every((it) => it.length === 0);
    if (isSame && check.missing.length === 0) {
      const text = mine.mayBeOnline ? published(live.number) : PAGES_ARE_ONLINE;
      return areOnline(mine, live.number, text);
    }
    // With nothing online there is nothing that they could undo.
    if (!isSame && live && mine.base !== null && mine.base !== live.number) {
      const undoes = mine.mayBeOnline
        ? 'Publishing them now would undo it.'
        : 'They were not published, because that would undo it.';
      return showWhyNot(mine, {
        why:
          `Somebody published version ${live.number} on ${dateOf(live)}, after these pages were ` +
          `started. ${undoes}`,
        refused: [],
        next: 'To publish your change too, make it again in pages that start from what is online now.',
      });
    }
    showChanges(mine, check, !isSame && live && mine.base === null);
  }

  function showWhyNot(mine, { why, refused, next }) {
    show('cannot');
    find('[data-from]').textContent = `New pages from ${mine.from}`;
    find('[data-why]').textContent = why;
    fill(find('[data-refused]'), refused);
    find('[data-next]').textContent = next;
  }

  /** `replaces`: whether they are pages of another start than the live ones. */
  function showChanges(mine, check, replaces) {
    show('changes');
    find('[data-from]').textContent = `New pages from ${mine.from}`;
    for (const kind of ['changed', 'added', 'removed']) {
      const list = find(`[data-list=${kind}]`);
      const paths = check[kind];
      if (paths.length === 0) {
        list.remove();
        continue;
      }
      list.open = paths.length <= 10;
      list.querySelector('[data-count]').textContent = paths.length;
      fill(list.querySelector('ul'), paths);
    }
    if (check.added.length + check.changed.length + check.removed.length > 0) {
      find('[data-lost]').remove();
    }
    const button = find('form button[type=submit]');
    if (replaces) {
      const tick = find('#replaces');
      button.disabled = true;
      tick.addEventListener('change', () => {
        button.disabled = !tick.checked;
      });
    } else {
      find('[data-replaces]').remove();
    }
    const missing = new Set(check.missing);
    whenSent(() => publish(mine, check.live, missing));
  }

  function fill(list, texts) {
    list.replaceChildren(
      ...texts.map((text) => {
        const item = document.createElement('li');
        item.textContent = text;
        return item;
      }),
    );
  }

  /**
   * Send the files that are `missing`, and publish. Pressed again, it goes on
   * where it stopped.
   */
  async function publish(mine, base, missing) {
    const files = entries(mine.files);
    for (let round = 0; round < ROUNDS; round += 1) {
      const stopped = await sendFiles(mine.files, missing);
      if (stopped) return notSent(stopped);
      say('Publishing…');
      const { status, says } = await ask('POST', 'versions', { base, files });
      if (status === 200 || status === 201) {
        return areOnline(mine, says.number, published(says.number));
      }
      if (status === 401) return signedOut();
      if (!isAnswer(status)) {
        mine.mayBeOnline = true;
        say(MAY_BE_ONLINE);
        return false;
      }
      if (says.error === 'outdated' || says.error === 'refused') {
        // The page says why, or shows anew what would change.
        if (says.error === 'outdated' && mine.base === null) news = CHANGED_MEANWHILE;
        return showSite();
      }
      if (says.error !== 'missing') return explain(problem(status));
      for (const sha256 of says.files) missing.add(sha256);
    }
    explain(NOT_KEPT);
  }

  function sendFiles(files, missing) {
    const all = missing.size;
    const sayHowFar = () => {
      say(`Sending the new pages: ${all - missing.size} of ${all} files.`);
    };
    if (all > 0) sayHowFar();
    const put = async (file) => (await ask('PUT', `files/${file.sha256}`, file.bytes)).status;
    return sendMissing(files, missing, put, sayHowFar);
  }

  function notSent({ status, file }) {
    if (status === 401) return signedOut();
    if (status === 413) return explain(`${file.path} is larger than your site takes.`);
    if (status === 507) return explain(NO_ROOM);
    explain(isAnswer(status) ? NOT_TAKEN : GO_ON);
  }

  function signedOut() {
    news = SIGNED_OUT;
    enter();
  }

  function drop() {
    if (shownPages.mayBeOnline) news = DID_NOT_ANSWER;
    forgetPages(shownPages);
    return open();
  }

  /** Ask whether the version `undo_to` shall come back, and bring it back. */
  function undo({ live, undo_to: to }) {
    show('undo');
    const version = `version ${to.number} of ${dateOf(to)}`;
    find('[data-question]').textContent = `Put ${version} back online?`;
    whenSent(async () => {
      news = '';
      const { status, says } = await ask('POST', 'undo', { base: live.number, to: to.number });
      // After an answer that got lost, what is online now is this very undo.
      const isDone =
        says.error === 'outdated' &&
        says.live?.number === live.number + 1 &&
        says.live.back_to === to.back_to;
      if (status === 201 || isDone) {
        news = `V${version.slice(1)} is back online.`;
        return showSite();
      }
      if (status === 401) return signedOut();
      if (says.error === 'another_version') {
        news = `V${version.slice(1)} is damaged and cannot come back. An older one can.`;
        return undo({ live, undo_to: says.undo_to });
      }
      if (says.error in NOT_UNDONE) {
        news = NOT_UNDONE[says.error];
        return showSite();
      }
      if (!isAnswer(status)) {
        news = DID_NOT_ANSWER;
        say(MAY_BE_BACK);
        return false;
      }
      explain(problem(status));
    });
  }

  function replace() {
    show('replace');
    const field = offerKey();
    const current = find('#current');
    whenSent(async () => {
      current.removeAttribute('aria-invalid');
      const { status } = await setKey(field, { current: current.value });
      if (status === 204) {
        news = KEY_REPLACED;
        return open();
      }
      if (!isAnswer(status)) {
        news = `${MAY_BE_REPLACED}.`;
        say(`${MAY_BE_REPLACED}, and press "Replace the key" again.`);
        return false;
      }
      news = linkWaits ? KEY_NOT_REPLACED : '';
      if (status === 401) return keyIsWrong();
      say(problem(status));
    });
  }

  async function leave() {
    await change(async () => {
      const { status } = await ask('DELETE', 'session');
      if (status !== 204) return say(problem(status));
      news = 'You are signed out.';
      enter();
    });
  }
}

if (typeof document !== 'undefined') start(window);
