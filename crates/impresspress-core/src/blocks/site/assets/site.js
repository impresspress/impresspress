// The page of the site's owner, at /b/site. `page.rs` has a <template> for each
// state of it; this shows the one that fits, and sends what is filled in.
//
// A key or a code is in this script and on the page, and in the body of the one
// request that needs it. It is never in an address that is sent, nor stored.

import { messagesFrom, showMessages } from './messages.js';
import { fingerprint, make } from './secrets.js';

const HERE = '/b/site';
const NO_ANSWER = 'The site did not answer. Please check your connection and try again.';
const NOT_TAKEN = 'The site did not take this. Please close this page and open it again.';
const NOT_THIS_KEY = 'That is not the key of this site.';
const SIGNED_OUT = 'You were signed out. Open your site again with your key.';
const KEY_SET = 'The key you saved is set. It opens your site.';
const KEY_NOT_SET = 'The key you just saw was not set. If you saved it, delete it.';
const KEY_REPLACED = 'The key was replaced. You can delete the old one now.';
const MAY_BE_REPLACED = 'The site did not answer, so the key may already be replaced. Keep both keys';
const KEY_NOT_REPLACED =
  'The key was not replaced. Keep the old one. If you saved the new one, delete it.';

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
  const when = new Date(live.published_at).toLocaleString('en-GB', {
    dateStyle: 'long',
    timeStyle: 'short',
  });
  return `Online since ${when}: ${files}, ${size}.`;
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
    messages,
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

  // The link can be opened in a tab that shows this page. That loads nothing.
  window.addEventListener('hashchange', () => {
    const brought = takeCode(window);
    if (!brought) return;
    code = brought;
    linkWaits = isSending;
    if (!isSending) return open();
  });
  await open();

  /** Show the state `name`. */
  function show(name) {
    turn += 1;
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
    if (news) say(news);
    if (name !== 'failed' && !linkWaits) news = '';
  }

  function say(text) {
    find('#says').textContent = text;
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
   */
  async function ask(method, name, body) {
    const mine = turn;
    let answer;
    try {
      const sent = await window.fetch(`${HERE}/api/${name}`, {
        method,
        headers: body && { 'Content-Type': 'application/json' },
        body: body && JSON.stringify(body),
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
    show('open');
    find('[data-live]').textContent = describe(says.live);
    if (!says.live) find('[data-look]').remove();
  }

  /** What visitors wrote. Until it is there the page stays as it is. */
  async function messages() {
    const refused = (status) => {
      if (status !== 401) return say(problem(status));
      news = SIGNED_OUT;
      enter();
    };
    say('One moment…');
    const { status, says } = await ask('GET', messagesFrom(0));
    if (status === null) return;
    if (status !== 200) return refused(status);
    show('messages');
    showMessages({ document, host: location.host, find, ask, say, refused, first: says });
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
