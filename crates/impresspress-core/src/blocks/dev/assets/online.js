// The page about going online (`online.rs`): puts the lines for the system of
// this browser first, says on a phone or tablet that a computer is needed,
// copies the lines, and hands the site over to one of somebody's own.
//
// The key of that site, and the link that makes it, are typed there. When one is
// pasted here all the same, it is gone from the field before anything reads it.

import { hostToRead, isOnThisComputer, siteAddress, withoutSecrets } from './address.js';
import { handOver } from './handover.js';
import { readZip } from './unzip.js';

const COPIED = 'Copied.';
const NOT_COPIED =
  'Your browser did not let this page copy. The lines are selected: copy them yourself.';

const ONLY_THE_ADDRESS =
  'Only the address stays here. Your key, and the link that makes it, are for your site alone: ' +
  'open the link in a tab of its own.';
const OTHER_WAY = 'Or take the zip, as it says below.';

const NOT_ON_THIS_DEVICE =
  'Only the computer where the program runs can open that address. Type one that starts with ' +
  'https://, or download your site here and take the zip to that computer.';

const hostOf = (address) => new URL(address).host;

const hereAlone = (address) =>
  isOnThisComputer(address) ? ' Only this computer can open that address.' : '';

/** What is said while the site at `address` gets the pages, by the state of that. */
const SAYS = {
  old: () =>
    'This browser is too old to hand the site over. Update it, or download your site and open ' +
    'the zip at your site in a newer one.',
  blocked: () =>
    `Your browser did not open the tab. Allow pop-up windows for this page and press again. ${OTHER_WAY}`,
  waiting: () =>
    'Your site has opened in another tab. Go on there. Keep this tab open until the pages are ' +
    'published.',
  silent: (address) =>
    `No answer from ${hostOf(address)} yet. Does the program still run, and is the address ` +
    'right? Look at the tab that opened, and then press again.',
  elsewhere: (_address, { address, isOurs }) =>
    isOurs
      ? `Your site answers at ${address}.`
      : `A site at ${address} asks for the pages. Is that yours? Use the address only if it is.`,
  unread: () =>
    'Your site could not be read here, so nothing was handed over. Load this page again, and ' +
    'then press again.',
  arrived: () =>
    'The pages have arrived. Look at them there and press Publish. If your site says that it ' +
    'waits for its owner, open the link the program printed, save your key, and go back to that ' +
    'tab.',
  published: (address) => `Your site is online at ${hostOf(address)}.${hereAlone(address)}`,
  // Nothing here knows whether the pages were changed since.
  'published before': (address) =>
    `Your pages went online at ${hostOf(address)}.${hereAlone(address)} What you changed since ` +
    'then is not there until you put it online again.',
};

/** In the tab's own storage from the press on: `{address, state, detail}`. */
const HAND_OVER = 'impresspress-dev:hand-over';

/** The zip is this site's own, and it kept its limits when it was written. */
const NO_LIMITS = { max_files: Infinity, max_site_bytes: Infinity, max_file_bytes: Infinity };

export function start(window) {
  const { document, navigator, location, sessionStorage } = window;
  const find = (id) => document.getElementById(id);

  // Whether a finger is what this device is used with first. A laptop with a
  // screen to touch has its touchpad for that.
  const isForFingers = (maxTouchPoints) =>
    maxTouchPoints > 0 && window.matchMedia('(pointer: coarse)').matches;

  // The package for a browser's system, 'phone' for a device the program does
  // not run on, or nothing where it cannot be told. An iPad says it is a Mac,
  // and no Mac has a screen to touch; an Android tablet that asks for the pages
  // of a computer says it is Linux. No browser tells an Apple chip from an
  // Intel processor, and not every one names an ARM processor.
  const systemOf = ({ userAgent, userAgentData, maxTouchPoints }) => {
    const mac = userAgent.includes('Macintosh');
    if (
      userAgentData?.platform === 'Android' ||
      /Android|iPhone|iPad|Mobi/.test(userAgent) ||
      (mac && maxTouchPoints > 1)
    ) {
      return 'phone';
    }
    if (mac) return 'darwin-arm64';
    if (userAgent.includes('Windows')) return 'windows-amd64';
    if (!userAgent.includes('Linux')) return null;
    if (/aarch64|arm/.test(userAgent)) return 'linux-arm64';
    return isForFingers(maxTouchPoints) ? 'phone' : 'linux-amd64';
  };

  // A page that could not say where the site can go has none of this.
  if (!find('online-steps')) return;

  const system = systemOf(navigator);
  if (system === 'phone') {
    find('online-phone').hidden = false;
    find('online-brought').hidden = true;
    find('online-steps').open = false;
  } else if (system) {
    const others = find('online-others');
    find('online-system').append(others.querySelector(`[data-system="${system}"]`));
    others.querySelector('summary').textContent = 'Another system';
    others.open = false;
  }

  document.addEventListener('click', async ({ target }) => {
    const button = target.closest('[data-action="online-copy"]');
    if (!button) return;
    const lines = find(button.dataset.copies);
    const status = button.nextElementSibling;
    status.textContent = '';
    try {
      await navigator.clipboard.writeText(lines.textContent);
      status.textContent = COPIED;
    } catch {
      window.getSelection().selectAllChildren(lines);
      status.textContent = NOT_COPIED;
    }
  });

  // A site without files has nothing to hand over yet.
  const form = find('online-hand-over');
  if (!form) return;
  const [field, button, says, look, use, done] = [
    'online-address',
    'online-bring',
    'online-says',
    'online-look',
    'online-use',
    'online-done',
  ].map(find);
  // On a phone the site is not on this device.
  if (system === 'phone') field.value = '';

  let handing = null;
  let elsewhere = '';

  function nameTheHost() {
    const { address } = siteAddress(field.value, location.origin);
    button.textContent = address ? `Put it online at ${hostToRead(address, field.value)}` : 'Put it online';
  }

  function say(text, { wrong = false, shown = [] } = {}) {
    says.textContent = text;
    if (wrong) field.setAttribute('aria-invalid', 'true');
    else field.removeAttribute('aria-invalid');
    for (const it of [look, use, done]) it.hidden = !shown.includes(it);
  }

  async function files() {
    const answer = await window.fetch('/b/dev/api/export');
    if (!answer.ok) throw new Error(`the export answered ${answer.status}`);
    return (await readZip(await answer.blob(), NO_LIMITS)).files;
  }

  /** What to do with the site at `address` from now on, in the place of another. */
  function handOverTo(address) {
    handing?.stop();
    field.value = address;
    nameTheHost();
    handing = handOver({ window, address, files, onState: (...state) => show(address, ...state) });
    return handing;
  }

  function show(address, state, detail) {
    // The others are over once this page is loaded again.
    if (['waiting', 'elsewhere', 'arrived', 'published'].includes(state)) {
      sessionStorage.setItem(HAND_OVER, JSON.stringify({ address, state, detail }));
    }
    if (state === 'elsewhere') elsewhere = detail.address;
    look.href = `${address}/`;
    say(SAYS[state](address, detail), {
      shown: { elsewhere: [use], published: [look, done], 'published before': [look, done] }[state],
    });
  }

  field.addEventListener('input', () => {
    const kept = withoutSecrets(field.value);
    const hadMore = kept !== field.value;
    if (hadMore) {
      const { address } = siteAddress(kept, location.origin);
      // The rest of a code that is typed by hand goes behind the slash, and not
      // into the name of the host.
      field.value = address ? `${address}/` : kept;
    }
    nameTheHost();
    const { address } = siteAddress(field.value, location.origin);
    if (hadMore) say(ONLY_THE_ADDRESS);
    else if (system === 'phone' && address && isOnThisComputer(address)) {
      say(NOT_ON_THIS_DEVICE, { wrong: true });
    } else if (field.getAttribute('aria-invalid')) say('');
  });

  form.addEventListener('submit', (event) => {
    event.preventDefault();
    const { address, problem } = siteAddress(field.value, location.origin);
    if (problem) {
      say(problem, { wrong: true });
      return field.focus();
    }
    handOverTo(address).open();
  });
  use.addEventListener('click', () => {
    // This button goes.
    button.focus();
    handOverTo(elsewhere).open();
  });
  done.addEventListener('click', () => {
    handing.stop();
    sessionStorage.removeItem(HAND_OVER);
    say('');
    button.focus();
  });

  // The site asks the page that opened it, also after that was loaded again.
  const kept = JSON.parse(sessionStorage.getItem(HAND_OVER));
  if (kept) {
    const handedOver = handOverTo(kept.address);
    if (kept.state === 'waiting') handedOver.wait();
    else if (kept.state === 'published') show(kept.address, 'published before');
    else show(kept.address, kept.state, kept.detail);
  }
  nameTheHost();
}

if (typeof document !== 'undefined') start(window);
