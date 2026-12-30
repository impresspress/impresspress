// Where new pages lead: every address of somebody else that a visitor gets to
// from them and not from what is online now. A swapped mail address behind an
// unchanged text is in no picture of a page and in no list of files.

import {
  addressOf,
  animatesLink,
  baseOf,
  decoded,
  elementsOf,
  isHtml,
  isPage,
  kindOf,
  linksOf,
  readPage,
  readXml,
  resolve,
  textOf,
} from './markup.js';
import { isolated } from './words.js';

const LOOKING = 'Looking at where these pages lead…';
const NOTHING_NEW = 'Nothing in these pages leads to a new address.';
const CHECK_THEM =
  'These pages lead to addresses that are not on your site today. Check them before you publish:';
const NOT_KNOWN = 'It could not be found out where these pages lead.';
const IN_PDFS = 'Links in these files are not looked at:';

/** How many addresses are added to the list at a time. */
const AT_A_TIME = 50;
/** The longest address that is shown whole. */
const MAX_SHOWN = 300;
/** How many files that are online are asked for at a time. */
const READ_AT_A_TIME = 3;
/** How long files are looked at before the page gets a turn. */
const MS_AT_A_TIME = 30;

/** How somebody gets to an address, in the order of the list. */
const KINDS = [
  ['search', 'Search engines are sent to '],
  ['mail', 'E-mail to '],
  ['phone', 'Phone call to '],
  ['other', 'Link to '],
  ['web', 'Link to '],
  // The policy of the site's pages has `form-action 'none'`.
  ['form', 'Named in a form, which sends nothing on your site: '],
];

/** The address in the `content` of a refresh, by the rule that browsers have. */
export function refreshesTo(content) {
  const [, rest] =
    /^\s*(?:\d|\.)[\d.]*(?=[\s;,])\s*[;,]?\s*(?:url\s*=\s*)?([^]*)$/i.exec(content) ?? [];
  if (!rest) return null;
  const quote = rest[0];
  if (quote !== '"' && quote !== "'") return rest;
  return rest.slice(1).split(quote)[0];
}

/** Each address in `root`, as `[how one gets there, what is written]`. */
function* addressesIn(root) {
  for (const element of elementsOf(root)) {
    for (const written of linksOf(element)) yield ['link', written];
    const the = (name) => element.getAttribute(name);
    if (isHtml(element, 'form') && the('action')) yield ['form', the('action')];
    if (isHtml(element, 'button', 'input') && the('formaction')) yield ['form', the('formaction')];
    if (isHtml(element, 'meta') && the('http-equiv')?.trim().toLowerCase() === 'refresh') {
      const written = refreshesTo(the('content') ?? '');
      if (written) yield ['link', written];
    }
    if (isHtml(element, 'link') && /(^|\s)canonical(\s|$)/i.test(the('rel'))) {
      if (the('href')) yield ['search', the('href')];
    }
    if (animatesLink(element)) {
      const values = ['from', 'to', 'by'].map(the).concat(the('values')?.split(';'));
      for (const written of values) if (written) yield ['link', written];
    }
  }
}

function kindOfLead(how, { protocol }) {
  if (how !== 'link') return how;
  if (protocol === 'mailto:') return 'mail';
  if (protocol === 'tel:') return 'phone';
  return protocol === 'https:' || protocol === 'http:' ? 'web' : 'other';
}

/** What `read` leads to outside of the site, into `found`. `false` when a part cannot be read. */
function collect(read, address, found) {
  const base = baseOf(read, address);
  let isWhole = true;
  for (const [how, written] of addressesIn(read)) {
    const to = resolve(written, base);
    // The site's policy lets no page run a script.
    if (!to || to.origin === address.origin || to.protocol === 'javascript:') continue;
    const kind = kindOfLead(how, to);
    found.set(`${kind} ${to.href}`, { kind, to });
  }
  // A page in a page, whose links can lead the whole tab away.
  for (const element of elementsOf(read)) {
    if (!isHtml(element, 'iframe') || !element.hasAttribute('srcdoc')) continue;
    const inner = readPage(element.getAttribute('srcdoc'));
    if (!inner || !collect(inner, base, found)) isWhole = false;
  }
  return isWhole;
}

/**
 * The addresses outside of the site at `origin` that the file leads to, by a
 * text that is the same for the same address. `isWhole` is false when it can
 * lead to more.
 */
export function leadsOf({ path, bytes }, origin) {
  const found = new Map();
  const kind = kindOf(path);
  if (kind === 'pdf') return { found, isWhole: false };
  if (!isPage(path) && kind !== 'svg' && kind !== 'xml') return { found, isWhole: true };
  const text = textOf(bytes);
  // A stylesheet of such a file can make any other page of it.
  if (!isPage(path) && text.includes('<?xml-stylesheet')) return { found, isWhole: false };
  const read = (isPage(path) ? readPage : readXml)(text);
  return {
    found,
    isWhole: read !== null && collect(read, addressOf(path, origin), found),
  };
}

/** Something that gives the page a turn when it has worked for long. */
function breaks() {
  let since = performance.now();
  return async () => {
    if (performance.now() - since < MS_AT_A_TIME) return;
    await new Promise((resolve) => setTimeout(resolve));
    since = performance.now();
  };
}

/**
 * The addresses that `files` lead to and those that are `online` do not.
 * `check` is what the site says about `files`, and `read` gets the content of
 * a file that is online. That is asked only for what changed, and only while
 * there is an address that is not known. `isWanted` says whether to go on.
 */
export async function newLeads({ files, online, check, read, origin, isWanted }) {
  const isNew = new Set([...check.added, ...check.changed]);
  const isGone = new Set([...check.changed, ...check.removed]);
  const pause = breaks();
  const leads = new Map();
  const closed = [];
  for (const file of files.filter(({ path }) => isNew.has(path))) {
    await pause();
    if (!isWanted()) return null;
    const { found, isWhole } = leadsOf(file, origin);
    if (!isWhole) closed.push(file.path);
    for (const [name, lead] of found) {
      if (!leads.has(name)) leads.set(name, { ...lead, on: [] });
      leads.get(name).on.push(file.path);
    }
  }

  const isOnline = (file) => {
    const { found, isWhole } = leadsOf(file, origin);
    for (const name of found.keys()) leads.delete(name);
    return isWhole;
  };
  for (const file of files.filter(({ path }) => !isNew.has(path))) {
    if (leads.size === 0) break;
    await pause();
    if (!isWanted()) return null;
    isOnline(file);
  }

  const waiting = online.filter(
    ({ path }) => isGone.has(path) && (isPage(path) || ['svg', 'xml'].includes(kindOf(path))),
  );
  const unread = [];
  let isSignedOut = false;
  const readSome = async () => {
    while (waiting.length > 0 && leads.size > 0 && !isSignedOut && isWanted()) {
      const { path, sha256 } = waiting.shift();
      const { status, bytes } = await read(sha256);
      if (status === 401) isSignedOut = true;
      if (status !== 200 || !isOnline({ path, bytes })) unread.push(path);
      await pause();
    }
  };
  await Promise.all(Array.from({ length: READ_AT_A_TIME }, readSome));
  return isWanted() ? { leads: [...leads.values()], closed, unread, isSignedOut } : null;
}

/** The start of `text`, and how long it is when that is not all. */
function shortened(text) {
  if (text.length <= MAX_SHOWN) return text;
  return `${text.slice(0, MAX_SHOWN)}… (${text.length.toLocaleString()} characters)`;
}

/**
 * Everybody whom a mail to `to` goes to, also those in its `cc` and `bcc`: each
 * once, and never cut, so that nobody is out of sight behind the others.
 */
function recipients({ pathname, search }) {
  const all = [pathname];
  for (const part of search.slice(1).split('&')) {
    const [name, ...value] = part.split('=');
    if (/^(to|cc|bcc)$/i.test(decoded(name))) all.push(value.join('='));
  }
  const named = new Map();
  for (const list of all) {
    const text = decoded(list);
    for (const one of (text ?? list).split(/[,;]/)) {
      const whom = one.trim();
      const isKnown = !whom || named.has(whom.toLowerCase());
      // Written as in an address again, where no letter looks like another.
      if (!isKnown) named.set(whom.toLowerCase(), text === null ? whom : encodeURI(whom));
    }
  }
  return [...named.values()].join(', ');
}

/**
 * What is said about an address: whom it is of comes first and whole, because
 * the rest can be long and made to look like another.
 */
export function describeLead({ kind, to, on }) {
  const [, label] = KINDS.find(([name]) => name === kind);
  const isWeb = to.protocol === 'https:' || to.protocol === 'http:';
  let whom = shortened(to.href);
  if (isWeb) whom = to.host;
  if (to.protocol === 'mailto:') whom = recipients(to) || whom;
  if (to.protocol === 'tel:') whom = shortened(to.href.slice('tel:'.length));
  const says = isWeb ? to.href !== `https://${to.host}/` : to.protocol === 'mailto:' && to.search;
  const more = on.length > 1 ? ` and ${on.length - 1} more` : '';
  return {
    label,
    whom,
    address: says ? shortened(to.href) : '',
    on: `On ${isolated(on[0])}${more}`,
  };
}

/** Those that one has to look at most come first, and those of one site together. */
function inOrder(leads) {
  const place = (kind) => KINDS.findIndex(([name]) => name === kind);
  const compare = (a, b) => (a < b ? -1 : Number(a > b));
  return [...leads].sort(
    (a, b) =>
      place(a.kind) - place(b.kind) ||
      compare(a.to.host, b.to.host) ||
      compare(a.to.href, b.to.href),
  );
}

function named(paths) {
  const more = paths.length > 3 ? ` and ${paths.length - 3} more` : '';
  return `${paths.slice(0, 3).map(isolated).join(', ')}${more}.`;
}

/**
 * Look where the new pages lead, and say it in the part of the page for it.
 * `sources` is what [`newLeads`] takes. `onSignedOut` is called when the site
 * does not know the owner any more.
 */
export async function showLeads({ document, find, sources, onSignedOut }) {
  const said = find('[data-leads-say]');
  const list = find('[data-list=leads]');
  const more = find('[data-leads-more]');
  const doubt = find('[data-leads-doubt]');
  const notes = find('[data-leads-closed]');
  const again = find('[data-leads-again]');
  let rest = [];

  const itemOf = (lead) => {
    const { label, whom, address, on } = describeLead(lead);
    const item = document.createElement('li');
    const name = document.createElement('strong');
    name.textContent = whom;
    const line = document.createElement('p');
    line.append(label, name);
    item.append(line);
    for (const text of [address, on].filter(Boolean)) {
      const part = document.createElement('p');
      part.textContent = text;
      item.append(part);
    }
    return item;
  };
  const showSome = () => {
    list.querySelector('ul').append(...rest.splice(0, AT_A_TIME).map(itemOf));
    more.hidden = rest.length === 0;
    more.textContent = `Show more (${rest.length.toLocaleString()} left)`;
  };

  const look = async () => {
    said.textContent = LOOKING;
    for (const part of [list, doubt, notes, again]) part.hidden = true;
    let result;
    try {
      result = await newLeads(sources);
    } catch (error) {
      console.error(error);
      said.textContent = NOT_KNOWN;
      again.hidden = false;
      return;
    }
    if (!result) return;
    if (result.isSignedOut && onSignedOut()) return;
    const { leads, closed, unread } = result;
    said.textContent = leads.length > 0 ? CHECK_THEM : NOTHING_NEW;
    rest = inOrder(leads);
    list.hidden = rest.length === 0;
    list.open = rest.length <= 10;
    list.querySelector('[data-count]').textContent = rest.length.toLocaleString();
    list.querySelector('ul').replaceChildren();
    showSome();
    const isUnsure = unread.length > 0 && leads.length > 0;
    doubt.hidden = again.hidden = !isUnsure;
    doubt.textContent =
      'Some of these may already be on your site: what is online now could not be read in ' +
      named(unread);
    notes.hidden = closed.length === 0;
    notes.textContent = `${IN_PDFS} ${named(closed)}`;
  };
  more.addEventListener('click', showSome);
  again.addEventListener('click', look);
  await look();
}
