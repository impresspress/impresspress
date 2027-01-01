// The page of the site's owner, at /b/site. `page.rs` has a <template> for each
// state of it; this shows the one that fits, and sends what is filled in.
//
// A key or a code is in this script and on the page, and in the body of the one
// request that needs it. It is never in an address that is sent, nor stored.

import { messagesBefore, readLabel, showMessages } from './messages.js';
import { changeElsewhere } from './outgoing.js';
import { newPages } from './pages.js';
import { fingerprint, make } from './secrets.js';
import {
  CHANGED_MEANWHILE,
  DID_NOT_ANSWER,
  dateOf,
  isAnswer,
  many,
  problem,
  sizeOf,
} from './words.js';
import { zips } from './zip.js';

const HERE = '/b/site';
const NOT_THIS_KEY = 'That is not the key of this site.';
const SIGNED_OUT = 'You were signed out. Open your site again with your key.';
const KEY_SET = 'The key you saved is set. It opens your site.';
const KEY_NOT_SET = 'The key you just saw was not set. If you saved it, delete it.';
const KEY_REPLACED = 'The key was replaced. You can delete the old one now.';
const MAY_BE_REPLACED =
  'The site did not answer, so the key may already be replaced. Keep both keys';
const KEY_NOT_REPLACED =
  'The key was not replaced. Keep the old one. If you saved the new one, delete it.';
const MAY_BE_BACK =
  'The site did not answer, so the version may already be back online. Press "Put it back ' +
  'online" again: it goes back only once.';
const UNDO_TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again. That is safe: it ' +
  'shows which version is online then.';

/** What to say when nothing can be undone. */
const NOT_UNDONE = {
  damaged:
    'The versions before this one are damaged and cannot come back. Your site stays as it is.',
  nothing_to_undo: 'There is no earlier version to go back to. Your site stays as it is.',
  outdated: CHANGED_MEANWHILE,
};

/** After this long without an answer the page says that it takes long. */
const MS_OF_PATIENCE = 30_000;

/** So long "Your site" waits until the site knows which messages were shown. */
const MS_OF_MARKING = 3_000;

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

/** What one version of a site is, in a sentence. */
export function describe(live) {
  if (!live) return 'Nothing is online yet.';
  const bytes = live.files.reduce((sum, file) => sum + file.size, 0);
  const files = many(live.files.length, 'file', 'files');
  return `Online since ${dateOf(live.published_at)}: ${files}, ${sizeOf(bytes)}.`;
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
    lost: () => lost('lost'),
    lostLink: () => lost('lostLink'),
    replace,
    leave,
    undo: () => undo(online),
    change: changeSite,
    drop: () => pages.drop(),
    messages,
    download: () => zip.download(),
    zip: () => zip.choose(online.limits),
    leaveOut: () => zip.leaveOut(),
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
  // Whether this browser was signed in when the site last said so, `null` while
  // that is not known.
  let wasSignedIn = null;
  // What the site said about what is online, in the state `open`.
  let online = null;
  // What it says is online now, whatever is shown.
  let live = null;
  // When the owner came to the messages, by the site's clock.
  let cameToMessages = '';
  // The requests that say which messages were shown, until they were waited for.
  let marking = null;
  // What to say when a change waits long for an answer, and the timer for it.
  let takesLong = '';
  let patience;

  const parts = {
    window,
    find,
    ask,
    read,
    change,
    whenSent,
    say,
    explain,
    keepNews: (text) => (news = text),
    show,
    showSite,
    open,
    enterAgain,
    signedOut,
    marks: (sent) => (marking = Promise.all([marking, sent])),
    state: () => state,
    isSending: () => isSending,
    isSignedIn: () => wasSignedIn === true,
  };
  const pages = newPages(parts);
  const workspace = changeElsewhere(parts);
  const zip = zips({ ...parts, take: pages.take });

  // The link can be opened in a tab that shows this page. That loads nothing.
  window.addEventListener('hashchange', () => {
    const brought = takeCode(window);
    if (!brought) return;
    code = brought;
    linkWaits = isSending;
    if (!isSending) return open();
  });
  // The way in can be found in another tab, on a phone too.
  document.addEventListener('visibilitychange', goOn);
  window.addEventListener('focus', goOn);
  if (window.isSecureContext) pages.expect();
  workspace.listen();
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
    pages.isDrawn();
    if (news) say(news);
    if (name !== 'failed' && !linkWaits) news = '';
  }

  function say(text) {
    const place = find('#says');
    place.textContent = text;
    // One that stays in sight can be longer than its box, which then scrolls,
    // with the keyboard too.
    if (!place.dataset.stays) return;
    place.scrollTop = 0;
    if (text) place.tabIndex = 0;
    else place.removeAttribute('tabindex');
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
    if (takesLong) waitFor(takesLong);
    return mine === turn ? answer : { status: null, says: {} };
  }

  /**
   * The content of a file that is online, whatever else the page does: its
   * status as in [`ask`], and the bytes when that is 200.
   */
  async function read(sha256) {
    const giveUp = new AbortController();
    const timer = window.setTimeout(() => giveUp.abort(), MS_OF_PATIENCE);
    try {
      const sent = await window.fetch(`${HERE}/api/files/${sha256}`, {
        method: 'GET',
        signal: giveUp.signal,
      });
      return {
        status: sent.status,
        bytes: sent.status === 200 ? await sent.arrayBuffer() : null,
      };
    } catch {
      return { status: 0, bytes: null };
    } finally {
      window.clearTimeout(timer);
    }
  }

  /** Say `text` when the site does not answer for long. Nothing is given up. */
  function waitFor(text) {
    window.clearTimeout(patience);
    takesLong = text;
    if (text) patience = window.setTimeout(() => say(text), MS_OF_PATIENCE);
  }

  /**
   * Do `send`, which asks the site for a change, one at a time. Until its
   * outcome is shown nothing else moves the page on. `send` gives `false` when
   * the outcome is not known; then a link that waits goes on waiting. `slow` is
   * what to say when the site takes long.
   */
  async function change(send, slow = '') {
    if (isSending) return;
    isSending = true;
    workspace.forget();
    turn += 1;
    enableButtons(false);
    say('One moment…');
    waitFor(slow);
    const isKnown = (await send()) !== false;
    waitFor('');
    enableButtons(true);
    isSending = false;
    if (linkWaits && isKnown) await open();
    // Pages can have come meanwhile.
    else await pages.settle();
  }

  function enableButtons(isEnabled) {
    const buttons = '[data-do], [data-copies], [data-older], [data-messages] button';
    for (const button of all(buttons)) button.disabled = !isEnabled;
  }

  /** Do `send` when the form is sent, as [`change`] does it. */
  function whenSent(send, slow) {
    const button = find('form button[type=submit]');
    find('form').addEventListener('submit', async (event) => {
      event.preventDefault();
      if (button.disabled) return;
      await change(async () => {
        button.setAttribute('aria-disabled', 'true');
        const isKnown = await send();
        button.removeAttribute('aria-disabled');
        return isKnown;
      }, slow);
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
    wasSignedIn = says.signed_in;
    if (says.signed_in) return showSite();
    if (says.key_set) return enter();
    show('waiting');
  }

  /**
   * Go on from a state without a way in, once another tab made the key or
   * signed in. Until then what is on the page stays, also what is typed there.
   * Whoever was signed in already is there on purpose, to get a new key.
   */
  async function goOn() {
    const hasNoKey = ['waiting', 'lostLink'].includes(state);
    if (!hasNoKey && !['enter', 'lost'].includes(state)) return;
    if (isSending || document.visibilityState !== 'visible') return;
    const { status, says } = await ask('GET', 'state');
    if (status !== 200) return;
    const isNew = says.signed_in && wasSignedIn === false;
    wasSignedIn = says.signed_in;
    if (isNew || (hasNoKey && says.key_set)) return open();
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
    marking = null;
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

  /** Ask for the key, now that this browser is signed out. */
  function enterAgain() {
    wasSignedIn = false;
    enter();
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
    // A link that was refused leads here without a word about that.
    wasSignedIn = null;
    const { status, says } = await ask('GET', 'state');
    if (status === 200) wasSignedIn = says.signed_in;
  }

  /** Wait for `marking`, but not for long. */
  async function untilMarked() {
    say('One moment…');
    let timer;
    const enough = new Promise((resolve) => {
      timer = window.setTimeout(resolve, MS_OF_MARKING);
    });
    await Promise.race([marking, enough]);
    window.clearTimeout(timer);
  }

  async function showSite() {
    if (marking) {
      const mine = turn;
      await untilMarked();
      if (mine !== turn) return;
      marking = null;
    }
    const { status, says } = await ask('GET', 'versions');
    if (status === null) return;
    if (status === 401) return enterAgain();
    if (status !== 200) return show('failed');
    if (says.live?.number !== live?.number) workspace.forget();
    live = says.live;
    pages.recognise(live);
    // The messages of a zip come right after its pages.
    if (zip.hasMessages() && !pages.hasZip()) return zip.showMessages();
    if (pages.areHere()) return pages.show(says.live);
    show('open');
    online = says;
    find('[data-live]').textContent = describe(says.live);
    find('[data-do=messages]').textContent = readLabel(says.new_messages);
    if (!says.live) {
      find('[data-look]').remove();
      find('[data-do=change]').remove();
      find('[data-do=download]').remove();
    }
    if (!says.undo_to) find('[data-do=undo]').remove();
  }

  /**
   * Open the browser workspace with what is online. Pages that are shown and
   * cannot go online are left out for it.
   */
  function changeSite() {
    const { isOpen, says } = workspace.open(live);
    if (!isOpen || state === 'open') return say(says);
    const isDropped = pages.drop();
    news = says;
    return isDropped;
  }

  function signedOut() {
    zip.forget();
    news = SIGNED_OUT;
    enterAgain();
  }

  /** Ask whether the version `undo_to` shall come back, and bring it back. */
  function undo({ live, undo_to: to }) {
    show('undo');
    const version = `version ${to.number} of ${dateOf(to.published_at)}`;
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
        const other = says.undo_to;
        news =
          other.number < to.number
            ? `V${version.slice(1)} is damaged and cannot come back. An older one can.`
            : `Version ${other.number} of ${dateOf(other.published_at)} can come back again.`;
        return undo({ live, undo_to: other });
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
    }, UNDO_TAKES_LONG);
  }

  /** What visitors wrote. Until it is there the page stays as it is. */
  async function messages() {
    const refused = (status) => (status === 401 ? signedOut() : say(problem(status)));
    say('One moment…');
    const { status, says } = await ask('GET', messagesBefore());
    if (status === null) return;
    if (status !== 200) return refused(status);
    // Looking for new ones is not coming again: what was new stays marked.
    if (state !== 'messages') cameToMessages = says.listed_at;
    show('messages');
    showMessages({
      ...parts,
      document,
      host: location.host,
      refused,
      since: cameToMessages,
      first: says,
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
      zip.forget();
      news = 'You are signed out.';
      enterAgain();
    });
  }
}

if (typeof document !== 'undefined') start(window);
