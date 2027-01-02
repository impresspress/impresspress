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

const PROJECT = '/b/dev/api/project';

const hostOf = (address) => new URL(address).host;

const dateOf = (time) =>
  new Date(time).toLocaleString(undefined, { dateStyle: 'long', timeStyle: 'short' });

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
    'The pages have arrived. Look at them there and press Publish. Keep this page open until ' +
    'then. If your site says that it waits for its owner, open the link the program printed, save ' +
    'your key, and go back to that tab.',
  published: (address) => `Your site is online at ${hostOf(address)}.${hereAlone(address)}`,
  // They went there from here, or came from there. Nothing here knows whether the
  // pages were changed since, nor whether others went online from elsewhere.
  before: (address, { version, published_at }) =>
    `The pages here are version ${version} of ${hostOf(address)}, from ${dateOf(published_at)}, plus ` +
    `anything you changed here since.${hereAlone(address)} A change is not online until you ` +
    'publish it. Only your site knows whether something newer is online now.',
};

/**
 * In the tab's own storage from the press on: what is on its way to the site at
 * `address`. Where the pages are online is not in here, but in the workspace
 * (`/b/dev/api/project`).
 *
 * `started_at` is the site of this workspace that it is about. `isWhole` says that
 * the pages are to replace all that is there, and `state` and `detail` what to
 * say, `null` once the pages are online. `rounds` has those of `handOver` for each
 * address: what went to one can still go online after a try of another.
 */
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
  const [field, button, says, look, use, others, refused, whole] = [
    'online-address',
    'online-bring',
    'online-says',
    'online-look',
    'online-use',
    'online-elsewhere',
    'online-refused',
    'online-whole',
  ].map(find);
  // `online` is what the workspace remembers: `{address, version, published_at}`
  // of the last time its pages went online, or `null`.
  const project = JSON.parse(form.dataset.project);
  // On a phone the site is not on this device.
  if (system === 'phone') field.value = '';

  let handing = null;
  let elsewhere = '';
  let kept = JSON.parse(sessionStorage.getItem(HAND_OVER));
  // The workspace began anew, and has another site.
  if (kept?.started_at !== project.started_at) kept = null;

  function nameTheHost() {
    const { address } = siteAddress(field.value, location.origin);
    const host = address ? ` at ${hostToRead(address, field.value)}` : '';
    const isChange = address && address === project.online?.address;
    button.textContent = `${isChange ? 'Publish the change' : 'Put it online'}${host}`;
    // The way past a site that does not take a change is for that site alone.
    refused.hidden = !isChange;
    whole.textContent = `Replace everything${host}`;
  }

  function say(text, { wrong = false, shown = [] } = {}) {
    // A screen reader reads what is written here, also when it is the same.
    if (says.textContent !== text) says.textContent = text;
    if (wrong) field.setAttribute('aria-invalid', 'true');
    else field.removeAttribute('aria-invalid');
    for (const it of [look, use]) it.hidden = !shown.includes(it);
  }

  async function fetched(path, options) {
    const answer = await window.fetch(path, options);
    if (!answer.ok) throw new Error(`${path} answered ${answer.status}`);
    return answer;
  }

  /** What the workspace remembers, as long as it holds the site of this page. */
  async function sameProject() {
    const now = await (await fetched(PROJECT)).json();
    if (now.started_at !== project.started_at) throw new Error('another site is here now');
    return now;
  }

  /** The pages for the site at `address`, and the version there that they start from. */
  async function pagesFor(address, isWhole) {
    // Asked first. So the files can only be newer than the version they name.
    const now = await sameProject();
    const start = !isWhole && now.online?.address === address ? now.online : null;
    const exported = await fetched('/b/dev/api/export');
    const zip = await exported.blob();
    // And once more, because another site can have been opened in between.
    await sameProject();
    return {
      base: start?.version ?? null,
      published_at: start?.published_at ?? null,
      files: (await readZip(zip, NO_LIMITS)).files,
      after: { online: now.online, site_sha256: exported.headers.get('X-Site-Sha256') },
    };
  }

  /**
   * The workspace remembers that its pages are `online`. They were the site
   * `site_sha256`, and handed over when it remembered `after`.
   */
  async function remember(online, { online: after, site_sha256 }) {
    const { started_at } = project;
    const answer = await window.fetch(PROJECT, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ started_at, online, after, site_sha256 }),
    });
    // They were those of an earlier site, which nothing here follows.
    if (answer.status === 409) return;
    if (!answer.ok) throw new Error(`${PROJECT} answered ${answer.status}`);
    project.online = (await answer.json()).online;
    nameTheHost();
  }

  /** What to do with the site at `address` from now on, in the place of another. */
  function handOverTo(address, isWhole = false) {
    handing?.stop();
    field.value = address;
    nameTheHost();
    const rounds = kept?.rounds ?? {};
    const it = { started_at: project.started_at, address, isWhole, rounds, state: null };
    const keep = (changes) => {
      kept = Object.assign(it, changes);
      sessionStorage.setItem(HAND_OVER, JSON.stringify(it));
    };
    handing = handOver({
      window,
      address,
      rounds: rounds[address],
      pages: () => pagesFor(address, it.isWhole),
      onRounds: (open) => keep({ rounds: { ...rounds, [address]: open } }),
      onPublished: (version, after) => remember({ address, ...version }, after),
      onState(state, detail) {
        // The others are over once this page is loaded again.
        if (['waiting', 'elsewhere', 'arrived'].includes(state)) keep({ state, detail });
        if (state === 'published') keep({ isWhole: false, state: null, detail: null });
        show(address, state, detail);
      },
    });
    return handing;
  }

  function show(address, state, detail) {
    if (state === 'elsewhere') elsewhere = detail.address;
    look.href = `${address}/`;
    say(SAYS[state](address, detail), {
      shown: { elsewhere: [use], published: [look], before: [look] }[state],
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
    const isElsewhere = system === 'phone' && address && isOnThisComputer(address);
    if (hadMore || isElsewhere) {
      const both = [hadMore && ONLY_THE_ADDRESS, isElsewhere && NOT_ON_THIS_DEVICE];
      say(both.filter(Boolean).join(' '), { wrong: isElsewhere });
    } else if (field.getAttribute('aria-invalid')) say('');
  });

  form.addEventListener('submit', (event) => {
    event.preventDefault();
    const { address, problem } = siteAddress(field.value, location.origin);
    if (problem) {
      say(problem, { wrong: true });
      if (others) others.open = true;
      return field.focus();
    }
    handOverTo(address).open();
  });
  use.addEventListener('click', () => {
    // This button goes.
    button.focus();
    handOverTo(elsewhere).open();
  });
  whole.addEventListener('click', () => handOverTo(project.online.address, true).open());

  // The site asks the page that opened it, also after that was loaded again.
  if (kept) {
    const handedOver = handOverTo(kept.address, kept.isWhole);
    if (kept.state === 'waiting') handedOver.wait();
    else if (kept.state) show(kept.address, kept.state, kept.detail);
  }
  if (project.online && !kept?.state) {
    field.value = project.online.address;
    show(project.online.address, 'before', project.online);
  }
  nameTheHost();
}

if (typeof document !== 'undefined') start(window);
