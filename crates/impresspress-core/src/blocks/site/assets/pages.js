// New pages on the page of the site's owner: they come from the tab of the
// sandbox they were made in, or from a zip, the owner sees what they change, and
// they go online.
//
// The files are in this script only, until the owner publishes them. When the
// page is loaded again, it asks the sandbox for them again. A zip has to be
// opened again.

import { listOf, sendMissing } from './changes.js';
import { takeFiles, tell } from './incoming.js';
import { showLeads } from './leads.js';
import { fileNames, isPage } from './markup.js';
import { showPages } from './preview.js';
import {
  CHANGED_MEANWHILE,
  DID_NOT_ANSWER,
  MS_BETWEEN,
  dateOf,
  isAnswer,
  isolated,
  many,
  problem,
  visible,
} from './words.js';

const WAITING = 'Waiting for the pages from the tab where you built your site.';
const SILENCE =
  'The tab where you built your site did not answer. Go back to it once, then return here. If ' +
  'that does not help, or that tab is closed, open it again and start from there.';
const NEWER =
  'Newer pages came from the tab where you built your site. Look at them before you publish.';
const SEE_THEM = 'Open your site to see what changes.';
const KEY_FIRST =
  'Leave this tab open while you open that link in another one. Once you have the key, come ' +
  'back: you see here what changes.';
const AFTER_THE_ZIP =
  'New pages came from the tab where you built your site. You see them after these.';
const NO_START_PAGE =
  'These pages have no start page (index.html), so the address of your site will show nothing.';
// Names the site, because the browser workspace has a page of the same title.
const notTakenOver = (host) =>
  `Nothing was changed. Press "Change this site" below, here at ${host}. Another tab then shows ` +
  'the newer pages, and asks before it replaces anything. Say yes, and make your change there ' +
  'again.';
const ALREADY_ONLINE = 'Nothing changed: these pages are already online.';
const TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again. That is safe: ' +
  'nothing is published twice, and the pages come again from the tab where you built your site ' +
  'if it is still open.';
const ZIP_TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again and open the zip ' +
  'once more. That is safe: nothing is published twice.';

/** What to say when pages did not go online: what happened, and what to do. */
const MAY_BE_ONLINE = [
  'The site did not answer, so the new pages may already be online.',
  'Press "Publish" again: nothing is published twice.',
];
const GO_ON = [
  'The site did not answer. The new pages are still here.',
  'Check your connection and press "Publish" again: it goes on with the files that are missing.',
];
const NOT_KEPT = [
  'The site did not keep all of the files.',
  'Please wait a minute and press "Publish" again.',
];
const NO_ROOM = [
  'There is no room for these pages where your site runs. Your site stays as it is.',
  'Make some room there, and then press "Publish" again.',
];

/** How often files are sent that the site says are still missing. */
const ROUNDS = 3;

/** In the tab's own storage while there are pages that are not online yet. */
const HAS_PAGES = 'impresspress-site:has-pages';

/**
 * In the tab's own storage: what the sandbox was last told of a publication, as
 * `[address, message]`.
 */
const TOLD = 'impresspress-site:told';
const MS_UNTIL_TOLD_AGAIN = 5000;

/** `files` as the site is told of them, without their content. */
function entries(files) {
  return files.map(({ path, sha256, size }) => ({ path, sha256, size }));
}

/** Whether these are the same files, in whatever order. */
function areSame(some, others) {
  const inOrder = (files) =>
    JSON.stringify(entries(files).sort((a, b) => (a.path < b.path ? -1 : 1)));
  return inOrder(some) === inOrder(others);
}

function published(number) {
  return `Published. This is version ${number}.`;
}

/**
 * The folder with all pages of a zip in it, a start page too, when the zip has a
 * start page once what is in the folder lies beside it. Other files that lie
 * there, which the pages can show, are then still found. `null` when nothing is
 * like that, or something would take the place of another: a computer replaces a
 * whole folder with one of the same name.
 */
function folderToEmpty(paths) {
  const pages = paths.filter(isPage);
  const folder = pages
    .filter((path) => path.endsWith('/index.html'))
    .map((path) => path.slice(0, -'index.html'.length))
    .find((it) => pages.every((path) => path.startsWith(it)));
  // It has to lie at the top, or in the one folder around everything.
  const lies = /^([^/]+\/)?[^/]+\/$/.exec(folder ?? '');
  if (!lies) return null;
  const place = lies[1] ?? '';
  if (!paths.every((path) => path.startsWith(place))) return null;
  const first = (path, start) => path.slice(start.length).split('/')[0].toLowerCase();
  const there = new Set(paths.map((path) => first(path, place)));
  const isTaken = paths.some((it) => it.startsWith(folder) && there.has(first(it, folder)));
  return isTaken ? null : folder.slice(0, -1);
}

/**
 * The part of the page that new pages are for. `page` is what it needs of the
 * rest: `site.js` has each of these functions.
 */
export function newPages(page) {
  const { window, find } = page;
  const { document } = window;
  const { addresses: listed, builtIn } = document.getElementById('sandboxes').dataset;
  const addresses = listed.split(/\s+/).filter(Boolean);
  const isBuiltIn = (address) => builtIn.split(' ').includes(address);

  /** Where the pages came from: the sandbox at `from`, or a zip with this name. */
  function origin({ from, zip }) {
    if (!from) return `Pages from the zip ${isolated(zip)}`;
    return `New pages from ${isBuiltIn(from) ? 'the page where you build your site' : from}`;
  }

  // How many sets of pages came.
  let arrivals = 0;
  // The newest set, until it is online or dropped: the address of the sandbox it
  // is `from`, or `null` and the name of its `zip`, the `round` it came in, the
  // version it was made from and when that was published, its files, and the how
  // manieth it is.
  let held = null;
  // While a zip is `held`: the newest set of the sandbox, which is shown after it.
  let waiting = null;
  // The set that the state on the page is about, `mine`, which another may have
  // followed since. `update` makes the buttons fit that.
  let shown = null;
  // What became of the set that is shown, in the two parts of `MAY_BE_ONLINE`.
  let outcome = ['', ''];
  // Sets that this tab published, or may have: `number` is their version when
  // that is known. The sandbox cannot know of a version at once, so the pages
  // it hands over next can still start from one of `bases`, which this version
  // replaced. `arrivals` is how many had come when the sandbox was told.
  let sent = [];
  // What is said about pages while there are none.
  let expected = '';

  /**
   * Say once more what the sandbox was last told of a publication. Its tab can
   * have been at another page, or a phone have thrown it away, and then nobody
   * heard it. It knows by the round whether this is news.
   */
  function tellAgain() {
    const told = JSON.parse(window.sessionStorage.getItem(TOLD));
    if (told && addresses.includes(told[0])) tell(window, told[0], 'published', told[1]);
  }

  /** Ask the sandbox for its pages, if this tab has or had to do with one. */
  function expect() {
    tellAgain();
    window.setInterval(tellAgain, MS_UNTIL_TOLD_AGAIN);
    // Nothing runs in a phone's tab any more soon after it is left.
    document.addEventListener('visibilitychange', tellAgain);
    const ask = takeFiles({
      window,
      addresses,
      onFiles: receive,
      onSilence: () => sayExpected(SILENCE),
    });
    const askAgain = () => {
      if (expected !== SILENCE || !window.opener) return;
      if (document.visibilityState !== 'visible') return;
      sayExpected(WAITING);
      ask();
    };
    // A phone may have stopped the sandbox's tab until somebody goes there.
    document.addEventListener('visibilitychange', askAgain);
    window.addEventListener('focus', askAgain);
    if (!window.opener && !window.sessionStorage.getItem(HAS_PAGES)) return;
    expected = WAITING;
    ask();
  }

  function sayExpected(text) {
    expected = text;
    showNote();
  }

  /** Another state is on the page. */
  function isDrawn() {
    shown = null;
    showNote();
  }

  /** Say that pages are here or waited for, where the state has a place for it. */
  function showNote() {
    const note = find('[data-pages]');
    if (!note) return;
    note.textContent = held ? `${origin(held)} are here. ${howToSee()}` : expected;
    note.hidden = !note.textContent;
  }

  const howToSee = () => (page.state() === 'waiting' ? KEY_FIRST : SEE_THEM);

  /** Keep the pages that came, and show them unless the owner is busy. */
  async function receive({ from, round, base, published_at, files }) {
    const arrival = (arrivals += 1);
    expected = '';
    const came = { from, round, base, published_at, arrival, files: await listOf(files) };
    if (arrival !== arrivals) return;
    const isLikeThese = (other) =>
      other &&
      from === other.from &&
      base === other.base &&
      published_at === other.published_at &&
      areSame(came.files, other.files);
    if (isLikeThese(held) || isLikeThese(waiting)) return;
    window.sessionStorage.setItem(HAS_PAGES, 'yes');
    if (hasZip()) {
      waiting = came;
      if (page.state() === 'changes' && !page.isSending()) page.say(AFTER_THE_ZIP);
      return showNote();
    }
    held = isLikeThese(shown?.mine) ? shown.mine : came;
    // These have a place for the note, and the owner goes on from there.
    if (['waiting', 'enter', 'messages', 'zip'].includes(page.state())) return showNote();
    if (page.isSending()) return;
    if (page.state() === 'changes') return offerNewer();
    // Anywhere else the owner is busy, and sees them afterwards.
    if (['', 'open', 'cannot'].includes(page.state())) return page.open();
  }

  /** Whether the pages that are here are those of a zip. */
  const hasZip = () => held !== null && !held.from;

  /**
   * Take the pages of a zip, and show them. The version they are of says
   * something only when it is one of this site. Pages of the sandbox that were
   * here are shown after them.
   */
  async function take({ name, files, from, messages }) {
    const isOwn = from?.address === window.location.origin;
    const list = await listOf(files);
    waiting = held;
    held = {
      from: null,
      zip: name,
      base: isOwn ? from.version : null,
      published_at: isOwn ? from.published_at : null,
      files: list,
      messages: messages?.length ?? 0,
    };
    return page.open();
  }

  /**
   * What the page shows is what goes online. So newer pages do not take its
   * place by themselves: a button does that, and until then nothing is
   * published.
   */
  function offerNewer() {
    shown.update();
    const [what, next] = outcome;
    page.say([what, held === shown.mine ? next : NEWER].join(' ').trim());
  }

  /** A change is done, during which nothing was moved. */
  function settle() {
    if (page.state() === 'open' && held) return page.open();
    if (page.state() === 'changes' && held !== shown.mine) offerNewer();
  }

  /** The pages `mine` are done with. Others that came meanwhile are not. */
  function letGo(mine) {
    if (held !== mine) return;
    held = waiting;
    waiting = null;
    if (!held) window.sessionStorage.removeItem(HAS_PAGES);
  }

  /** `mine` as a set that takes the place of `live`. */
  function toSend(mine, live) {
    const bases = new Set([mine.base]);
    // Pages of another start replace what is online, and do not follow it.
    if (live && !['older', 'other'].includes(startOf(mine, live))) {
      bases.add(live.number);
      for (const it of sent.filter(({ number }) => number === live.number)) {
        for (const base of it.bases) bases.add(base);
      }
    }
    const { from, round } = mine;
    return { from, round, bases, files: entries(mine.files), number: null, arrivals: 0 };
  }

  /** The set `it` is online, as that version. */
  function isOnline(it, { number, published_at }, text) {
    sent = [{ ...it, number, arrivals }];
    if (it.from) {
      const news = { round: it.round, version: number, published_at };
      window.sessionStorage.setItem(TOLD, JSON.stringify([it.from, news]));
      tell(window, it.from, 'published', news);
    }
    page.keepNews(text);
    if (held?.from === it.from && areSame(held.files, it.files)) letGo(held);
  }

  /**
   * Look whether `live` is a set that this tab sent without hearing what
   * became of it.
   */
  function recognise(live) {
    const it = sent.find(({ number, files }) => !number && live && areSame(files, live.files));
    if (it) isOnline(it, live, published(live.number));
  }

  /**
   * What the start of the pages `mine` is to `live`: `live` itself, which they
   * change; one after which something was `undone`; an `older` one; or none,
   * and so they are of an `other` site.
   */
  function startOf({ from, base, arrival, published_at }, live) {
    if (!live) return 'live';
    // The site was put back from a copy that is older than these pages. It can
    // have gone on since, and then its versions have the same numbers.
    const isOther = base === live.number && published_at !== live.published_at;
    if (base > live.number || isOther) return 'other';
    if (base === live.number) return 'live';
    const starts = [base];
    for (const it of sent) {
      // A zip does not go on from what this tab published.
      if (!from || it.from !== from || !it.number || !it.bases.has(base)) continue;
      // Once the sandbox knows of a version, no start means another site.
      if (base !== null || arrival <= it.arrivals) starts.push(it.number);
    }
    if (starts.includes(live.number)) return 'live';
    // A publication goes back to the version just before it. An undo keeps the
    // `back_to` of the version whose content it brings back, so what lies
    // between is that content or was built on it: nothing there is unseen.
    if (starts.some((it) => it > live.back_to && it < live.number)) return 'undone';
    return base === null ? 'other' : 'older';
  }

  /** What the pages that are here would change, or why they cannot go online. */
  async function show(live) {
    const mine = held;
    const asked = { files: entries(mine.files) };
    const { status, says: check } = await page.ask('POST', 'check', asked);
    if (status === null) return;
    if (status === 401) return page.enterAgain();
    if (status !== 200) return page.show('failed');
    if (held !== mine || check.live !== (live?.number ?? 0)) return page.showSite();

    if (check.refused.length > 0) {
      return showWhyNot(mine, {
        why: 'They break rules of your site.',
        refused: check.refused,
        next: mine.from
          ? 'Put this right in the tab where you built your site, and send the pages from there ' +
            'again.'
          : 'Put this right where you made the pages, pack them into a zip again, and open that.',
      });
    }
    const isSame = [check.added, check.changed, check.removed].every((it) => it.length === 0);
    if (isSame && check.missing.length === 0) {
      isOnline(toSend(mine, live), live, ALREADY_ONLINE);
      return page.showSite();
    }
    const start = isSame ? 'live' : startOf(mine, live);
    // Whoever opens an old zip can mean to go back to it.
    if (start === 'older' && mine.from) {
      return showWhyNot(mine, {
        why:
          `Version ${live.number} has been online since ${dateOf(live.published_at)}, after these pages ` +
          'were started. Publishing them now would undo it.',
        refused: [],
        next: notTakenOver(window.location.host),
        isOlder: true,
      });
    }
    showChanges(mine, live, check, start);
  }

  function showWhyNot(mine, { why, refused, next, isOlder = false }) {
    page.show('cannot');
    // Only then the site as it is online is what to start from.
    if (isOlder) find('[data-do=drop]').className = 'quiet';
    else find('[data-do=change]').remove();
    shown = { mine };
    find('[data-from]').textContent = origin(mine);
    find('[data-why]').textContent = why;
    fill('refused', refused);
    find('[data-next]').textContent = next;
  }

  function showChanges(mine, live, check, start) {
    page.show('changes');
    find('[data-from]').textContent = origin(mine);
    for (const kind of ['changed', 'added', 'removed']) fill(kind, check[kind]);
    if (mine.messages > 0) {
      const more = find('[data-more]');
      more.textContent =
        `This zip also holds ${many(mine.messages, 'message', 'messages')}. After this you are ` +
        `asked about ${mine.messages === 1 ? 'it' : 'them'}.`;
      more.hidden = false;
    }
    if (check.added.length + check.changed.length + check.removed.length > 0) {
      find('[data-lost]').remove();
    }
    sayStart(mine);
    const button = find('form button[type=submit]');
    const newer = find('[data-newer]');
    const tick = find('#replaces');
    const isReplacing = start !== 'live';
    if (start === 'undone') {
      find('[data-start]').textContent =
        `Something was undone on ${dateOf(live.published_at)}, after these pages were started. ` +
        'Publishing them replaces the whole site.';
    }
    if (start === 'older') {
      find('[data-start]').textContent =
        `This zip holds version ${mine.base} of ${dateOf(mine.published_at)}. Version ` +
        `${live.number} of ${dateOf(live.published_at)} is online. Publishing the zip replaces ` +
        `everything that was published since version ${mine.base}. "Undo" brings it back.`;
    }
    if (!isReplacing) find('[data-replaces]').remove();
    const update = () => {
      newer.hidden = held === mine;
      button.disabled = held !== mine || (isReplacing && !tick.checked);
    };
    tick.addEventListener('change', update);
    shown = { mine, update };
    outcome = ['', ''];
    update();
    const missing = new Set(check.missing);
    page.whenSent(() => publish(mine, live, missing), mine.from ? TAKES_LONG : ZIP_TAKES_LONG);
    look(mine, live, check);
  }

  /** Say so when no file of `mine` is what the address of the site shows. */
  function sayStart(mine) {
    const paths = mine.files.map(({ path }) => path);
    const [start] = fileNames(new URL('/', window.location.origin));
    if (paths.includes(start)) return;
    const place = find('#no-start');
    place.textContent = NO_START_PAGE;
    place.hidden = false;
    const written = paths.find((path) => path.toLowerCase() === start);
    if (written) place.textContent += ` ${isolated(written)} has to be written ${start}.`;
    const folder = mine.from ? null : folderToEmpty(paths);
    if (!folder) return;
    place.textContent +=
      ` There is one in the folder ${isolated(folder)}, but it has to be outside of any folder: ` +
      'move everything out of that folder, next to the other files, and pack them all again.';
  }

  /** Show what the pages `mine`, which are the ones on the page, look like and lead to. */
  function look(mine, live, check) {
    const here = shown;
    const of = { files: mine.files, check, origin: window.location.origin };
    showPages({ document, find, ...of });
    showLeads({
      document,
      find,
      sources: {
        ...of,
        online: live?.files ?? [],
        read: page.read,
        isWanted: () => shown === here,
      },
      onSignedOut() {
        // A publication on its way hears that itself.
        if (page.isSending()) return false;
        page.signedOut();
        return true;
      },
    });
  }

  /** Show `texts` in the list `kind`, closed when there are many. */
  function fill(kind, texts) {
    const list = find(`[data-list=${kind}]`);
    if (texts.length === 0) return list.remove();
    list.open = texts.length <= 10;
    list.querySelector('[data-count]').textContent = texts.length;
    list.querySelector('ul').replaceChildren(
      ...texts.map((text) => {
        const item = document.createElement('li');
        item.textContent = kind === 'refused' ? visible(text) : isolated(text);
        return item;
      }),
    );
  }

  /**
   * Send the files that are `missing`, and publish in the place of `live`.
   * Pressed again, it goes on where it stopped.
   */
  async function publish(mine, live, missing) {
    const set = toSend(mine, live);
    for (let round = 0; round < ROUNDS; round += 1) {
      const stopped = await sendFiles(mine.files, missing);
      if (stopped) return notSent(stopped);
      page.say('Publishing…');
      const asked = { base: live?.number ?? 0, files: set.files };
      const { status, says } = await page.ask('POST', 'versions', asked);
      if (status === 200 || status === 201) {
        isOnline(set, says, published(says.number));
        return page.showSite();
      }
      if (status === 401) return page.signedOut();
      if (!isAnswer(status)) {
        sent.push(set);
        failed(MAY_BE_ONLINE);
        return false;
      }
      if (says.error === 'outdated' || says.error === 'refused') {
        // The page says why, or shows anew what would change.
        const isShownAnew = !mine.from || mine.base === null;
        if (says.error === 'outdated' && isShownAnew) page.keepNews(CHANGED_MEANWHILE);
        return page.showSite();
      }
      if (says.error !== 'missing') return failed([problem(status), '']);
      for (const sha256 of says.files) missing.add(sha256);
    }
    failed(NOT_KEPT);
  }

  async function sendFiles(files, missing) {
    if (missing.size === 0) return null;
    const bar = find('[data-progress]');
    const all = missing.size;
    let saidAt = -Infinity;
    const showHowFar = () => {
      bar.value = all - missing.size;
      // A screen reader reads each of them out.
      if (Date.now() - saidAt < MS_BETWEEN) return;
      saidAt = Date.now();
      page.say(`Sending the new pages: ${bar.value} of ${all} files.`);
    };
    bar.max = all;
    bar.hidden = false;
    showHowFar();
    const put = async (file) => (await page.ask('PUT', `files/${file.sha256}`, file.bytes)).status;
    const stopped = await sendMissing(files, missing, put, showHowFar);
    bar.hidden = true;
    return stopped;
  }

  function notSent({ status, file }) {
    if (status === 401) return page.signedOut();
    if (status === 413)
      return failed([`${isolated(file.path)} is larger than your site takes.`, '']);
    if (status === 507) return failed(NO_ROOM);
    failed(isAnswer(status) ? [problem(status), ''] : GO_ON);
  }

  function failed(why) {
    outcome = why;
    page.explain(why.join(' ').trim());
  }

  /** Do not publish the pages that are shown. */
  function drop() {
    const { mine } = shown;
    if (sent.some((it) => !it.number && areSame(it.files, mine.files))) {
      page.keepNews(DID_NOT_ANSWER);
    }
    letGo(mine);
    return page.open();
  }

  return {
    expect,
    isDrawn,
    settle,
    recognise,
    areHere: () => held !== null,
    hasZip,
    take,
    show,
    drop,
  };
}
