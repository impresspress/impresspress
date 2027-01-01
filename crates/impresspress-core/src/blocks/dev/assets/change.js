// The page on which a site that is online comes here to be changed (`change.rs`).
// Its own page opened this one and hands it over (`ui/assets/incoming.js`).
//
// Any page can open this one and say that it is a site. So nothing is taken but
// what the tab that opened this one answers, its host is named as the browser
// tells it and not as the message does, and nothing leaves this page before
// somebody says yes.

import { siteAddress } from './address.js';
import { takeFiles } from './incoming.js';
import { inWords, listed, named, putHere, whyNot } from './replace.js';

const COMING =
  'Your site is on its way. This can take a minute the first time. Keep the tab of your site open.';
const SILENT =
  'Nothing has arrived from your site yet. Go back to its tab once, and then come here again. If ' +
  'that does not help, press "Change this site" there again.';
const NO_TAB =
  'This page opens from your own site. Go to the page where you type your key and press "Change ' +
  'this site" there. Nothing was changed here.';
const REPLACING = 'Putting your site here.';
const NOT_KEPT = 'This site cannot be changed in the browser, and nothing was replaced:';
const NO_ROOM =
  'There is no room for this site in this browser. Nothing was replaced. Press "Change this site" ' +
  'in another browser.';
const NO_ANSWER =
  'That did not work. Press again. If it does not help, press "Change this site" at your site once ' +
  'more.';

export function start(window) {
  const { document, location } = window;
  const find = (id) => document.getElementById(id);
  const [page, says, refused, question, ask, host, size, elsewhere, known, own] = [
    'change',
    'change-says',
    'change-refused',
    'change-question',
    'change-ask',
    'change-host',
    'change-size',
    'change-elsewhere',
    'change-known',
    'change-own',
  ].map(find);
  const [begun, again, first, lost, press, keep, done, isHere] = [
    'change-begun',
    'change-again',
    'change-first',
    'change-lost',
    'change-replace',
    'change-keep',
    'change-done',
    'change-is-here',
  ].map(find);

  // The site that the question is about: its files, which are `null` when that is
  // not known, where it is online, and whether work is in it that is lost.
  let { here } = page.dataset;
  let filesHere = JSON.parse(page.dataset.files);
  let online = JSON.parse(page.dataset.published);
  let isUnpublished = page.dataset.unpublished === 'true';
  // What came: the files, and where they are online.
  let came = null;

  /** `parts` are texts and elements, which a person on a phone may not see yet. */
  function say(...parts) {
    says.replaceChildren(...parts);
    if (parts.length > 0) says.scrollIntoView({ block: 'nearest' });
  }

  const hostOf = (address) => new URL(address).host;

  function askAbout({ files, from }) {
    const isTheSame =
      filesHere !== null &&
      files.length === Object.keys(filesHere).length &&
      files.every(({ path, sha256 }) => filesHere[path] === sha256);
    const isLost = isUnpublished && !isTheSame;
    const isKnown = online?.address === from.address;
    const isBegun =
      isLost &&
      isKnown &&
      online.version === from.version &&
      online.published_at === from.published_at;
    const name = hostOf(from.address);
    ask.replaceChildren('Change ', named(document, 'bdi', name), ' here?');
    host.textContent = name;
    size.textContent = `version ${from.version}, ${inWords(files)}`;
    elsewhere.hidden = !online || isKnown;
    if (online) known.textContent = hostOf(online.address);
    // Who has worked on the site there, or put it there, has answered this before.
    own.hidden = isKnown;
    begun.hidden = !isBegun;
    first.hidden = isBegun;
    lost.hidden = !isLost;
    keep.hidden = !isLost;
    press.textContent = `Change ${name} here`;
    question.hidden = false;
  }

  const takes = takeFiles({
    window,
    addresses: ['*'],
    // Only an answer, and only of a site that is online where a browser reaches
    // it from here.
    accepts: (origin, { round, base }) =>
      round !== null &&
      base !== null &&
      siteAddress(origin, location.origin).address === origin,
    async onFiles({ from: address, base: version, published_at, files }) {
      came = { files: await listed(files), from: { address, version, published_at } };
      say();
      askAbout(came);
      ask.focus();
    },
    onSilence: () => say(window.opener ? SILENT : NO_TAB),
  });
  function wait() {
    say(COMING);
    takes();
  }

  function show({ status, said }) {
    if (status === 200) {
      say();
      question.hidden = true;
      done.hidden = false;
      isHere.focus();
    } else if (said?.error === 'refused') {
      question.hidden = true;
      say(NOT_KEPT);
      refused.replaceChildren(...said.refused.map((it) => named(document, 'li', it)));
      refused.hidden = false;
    } else {
      if (said?.error === 'changed') {
        // What was changed meanwhile is work that is in no download yet, also where
        // the same files were here before.
        ({ here, online } = said);
        filesHere = null;
        isUnpublished = true;
        askAbout(came);
      }
      say(...whyNot(document, { status, said }, { noRoom: NO_ROOM, noAnswer: NO_ANSWER }));
    }
  }

  async function replace() {
    for (const it of [press, again]) it.disabled = true;
    say(REPLACING);
    try {
      const progress = (sent) => say(`${REPLACING} ${sent}`);
      show(await putHere(window, { here, ...came, progress }));
    } catch {
      say(NO_ANSWER);
    }
    for (const it of [press, again]) it.disabled = false;
  }
  for (const it of [press, again]) it.addEventListener('click', replace);

  // A phone stops the tab of the site while this one is in front. Whoever comes
  // back from there has woken it.
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden && !came && window.opener) wait();
  });
  wait();
}

if (typeof document !== 'undefined') start(window);
