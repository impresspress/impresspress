// The page of the site's owner, at /b/site. `page.rs` has a <template> for each
// state of it; this shows the one that fits, and sends what is filled in.
//
// A key or a code is in this script and on the page, and in the body of the one
// request that needs it. It is never in an address that is sent, nor stored.

import { fingerprint, make } from './secrets.js';

const HERE = '/b/site';
const NO_ANSWER = 'The site did not answer. Please check your connection and try again.';
const NOT_TAKEN = 'The site did not take this. Please close this page and open it again.';
const NOT_THIS_KEY = 'That is not the key of this site.';

const REFUSED_LINK = {
  code_used:
    'This code was already used. If it was not you, set a fresh one: see "I lost the key".',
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

/** What to say when a request came to nothing for no reason of the person's. */
function problem(status) {
  return status === 0 || status >= 500 ? NO_ANSWER : NOT_TAKEN;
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
  const actions = { open, enter, lost, replace, leave };
  // Which of the states drawn is the last: an answer that comes later than
  // that has nothing to say any more.
  let turn = 0;

  // The link can be opened in a tab that shows this page. That loads nothing.
  window.addEventListener('hashchange', () => {
    const brought = takeCode(window);
    if (!brought) return;
    code = brought;
    return open();
  });
  await open();

  /** Show the state `name`. */
  function show(name) {
    const isFirst = turn === 0;
    turn += 1;
    page.replaceChildren(document.getElementById(`state-${name}`).content.cloneNode(true));
    const heading = find('h1');
    document.title = heading.textContent;
    // So that somebody who does not see the page hears where they are.
    if (!isFirst) heading.focus();
    const address = find('#address');
    if (address) address.value = location.host;
    for (const button of all('[data-do]')) {
      button.addEventListener('click', () => actions[button.dataset.do]());
    }
    for (const button of all('[data-copies]')) {
      button.addEventListener('click', () => copy(find(`#${button.dataset.copies}`)));
    }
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

  /** Call `send` when the form is sent, and once at a time. */
  function whenSent(send) {
    const button = find('form button[type=submit]');
    let isSending = false;
    find('form').addEventListener('submit', async (event) => {
      event.preventDefault();
      if (isSending || button.disabled) return;
      isSending = true;
      button.setAttribute('aria-disabled', 'true');
      say('');
      await send();
      button.removeAttribute('aria-disabled');
      isSending = false;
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
    if (answer.status !== 204 && answer.status !== null) field.type = 'text';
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
  async function open(news = '') {
    if (!window.isSecureContext) return show('insecure');
    if (code) return makeKey();
    const { status, says } = await ask('GET', 'state');
    if (status === null) return;
    if (status !== 200) return show('failed');
    if (says.signed_in) return showSite(news);
    if (says.key_set) return enter(news);
    show('waiting');
  }

  function makeKey() {
    if (!/^code_[0-9a-z]{32}$/.test(code)) return refuseLink('damaged');
    show('make');
    const field = offerKey();
    whenSent(async () => {
      const { status, says } = await setKey(field, { code });
      if (status === null) return;
      if (status === 204) {
        code = null;
        return open();
      }
      if (says.error in REFUSED_LINK) return refuseLink(says.error);
      say(problem(status));
    });
  }

  function refuseLink(why) {
    code = null;
    show('refused');
    find('[data-why]').textContent = REFUSED_LINK[why];
    // No key was shown for a link that is damaged.
    if (why === 'damaged') find('[data-not-set]').remove();
  }

  function enter(news = '') {
    show('enter');
    say(news);
    const field = find('#current');
    whenSent(async () => {
      field.removeAttribute('aria-invalid');
      const { status } = await ask('POST', 'session', { key: field.value });
      if (status === null) return;
      if (status === 204) return open();
      if (status === 401) return keyIsWrong();
      say(problem(status));
    });
  }

  async function lost() {
    const fresh = make('code_');
    const value = await fingerprint(fresh);
    show('lost');
    find('#link').value = `${location.origin}${HERE}#${fresh}`;
    find('#value').value = value;
  }

  async function showSite(news) {
    const { status, says } = await ask('GET', 'versions');
    if (status === null) return;
    if (status === 401) return enter();
    if (status !== 200) return show('failed');
    show('open');
    find('[data-live]').textContent = describe(says.live);
    if (!says.live) find('[data-look]').remove();
    say(news);
  }

  function replace() {
    show('replace');
    const field = offerKey();
    const current = find('#current');
    whenSent(async () => {
      current.removeAttribute('aria-invalid');
      const { status } = await setKey(field, { current: current.value });
      if (status === null) return;
      if (status === 204) return open('The key was replaced. The old one no longer works.');
      if (status === 401) return keyIsWrong();
      say(problem(status));
    });
  }

  async function leave() {
    const { status } = await ask('DELETE', 'session');
    if (status === null) return;
    if (status !== 204) return say(problem(status));
    enter('You are signed out.');
  }
}

if (typeof document !== 'undefined') start(window);
