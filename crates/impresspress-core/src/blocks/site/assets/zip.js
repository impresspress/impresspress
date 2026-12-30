// The site as a zip, on the page of its owner: it is made here, and one of this
// or another site is opened here. The pages of such a zip go the way of all new
// pages (`pages.js`). Its messages are asked about after that.

import { canReadZips, readZip, ZipRefused } from './unzip.js';
import { MS_BETWEEN, dateOf, isAnswer, isolated, many, problem, sizeOf } from './words.js';

const TOO_OLD =
  'This browser is too old to open a zip. Update it, or open this page in a newer browser, on ' +
  'this device or on another one. Everything else here works in this browser too.';
const NOT_OPENED = 'This zip could not be opened in this browser.';
const MAKING_TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again and start over.';
const OPENING_TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again and choose the zip ' +
  'once more. That is safe: nothing is published yet.';
const ADDING_TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again and open the zip ' +
  'once more. That is safe: no message comes in twice.';
const GO_ON =
  'The site did not answer. Check your connection and press the button again: it goes on with ' +
  'the messages that are left, and none comes in twice.';

/** How many messages the site takes at a time. */
const AT_A_TIME = 100;

/**
 * More characters than any message has that the form takes, with its name and
 * address. The site does not look at a list with one that is much longer.
 */
const LONGEST = 20_000;

/** What `messages` make when they are taken in: lists that the site takes at a time. */
function inParts(messages) {
  const parts = [];
  for (let at = 0; at < messages.length; at += AT_A_TIME) {
    parts.push(messages.slice(at, at + AT_A_TIME));
  }
  return parts;
}

/**
 * The part of the page for zips. `page` is what it needs of the rest: `site.js`
 * has each of these functions.
 */
export function zips(page) {
  const { window, find } = page;
  // The address, in this browser only, of the zip that was made last.
  let made = '';
  // The messages of the zip that was opened, until they are in or left out:
  // `parts` that are still to be sent, `ahead` the ones with a time to come, and
  // how many there are, came in, were here and cannot come in.
  let brought = null;

  /** Forget the zip that was made: it can hold messages. */
  function forget() {
    if (made) URL.revokeObjectURL(made);
    made = '';
  }

  function download() {
    page.show('download');
    page.whenSent(async () => {
      const withMessages = find('#with-messages').checked;
      const { status, says, zip } = await ask(withMessages);
      if (status === 401) return page.signedOut();
      if (says.error === 'nothing_online') return page.showSite();
      if (says.error === 'unreadable') {
        return page.explain(
          `There is no zip, because ${isolated(says.path)} could not be read where your site ` +
            'runs. Try again in a minute. If that does not help, publish your pages again from ' +
            'where you made them: that puts it right.',
        );
      }
      if (!zip) return page.explain(problem(status));
      forget();
      made = URL.createObjectURL(zip);
      const link = find('[data-zip]');
      const now = new Date();
      // The day it is here, not the one in Greenwich.
      const day = [now.getFullYear(), now.getMonth() + 1, now.getDate()]
        .map((it) => String(it).padStart(2, '0'))
        .join('-');
      const host = window.location.hostname.replace(/[^\w.-]/g, '');
      link.href = made;
      link.download = `${host}-${day}${withMessages ? '-with-messages' : ''}.zip`;
      link.hidden = false;
      link.click();
      page.explain(
        `The zip is ready (${sizeOf(zip.size)}). If your browser did not save it, press "Save ` +
          'the zip". If that does nothing either, open this page in your usual browser and not ' +
          'inside another app.',
      );
    }, MAKING_TAKES_LONG);
  }

  async function ask(withMessages) {
    try {
      const sent = await window.fetch('/b/site/download', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ messages: withMessages }),
      });
      if (sent.status === 200) return { status: 200, says: {}, zip: await sent.blob() };
      return { status: sent.status, says: await sent.json() };
    } catch {
      return { status: 0, says: {} };
    }
  }

  /** Let the owner choose a zip, whose pages have to fit `limits`. */
  function choose(limits) {
    page.show('zip');
    if (!canReadZips()) {
      find('[data-choose]').remove();
      return page.say(TOO_OLD);
    }
    const field = find('#zip');
    field.addEventListener('change', async () => {
      const [file] = field.files;
      if (!file) return;
      await page.change(async () => {
        field.disabled = true;
        const zip = await read(file, limits);
        // So that the same file can be chosen again.
        field.value = '';
        field.disabled = false;
        if (!zip) return field.focus();
        bring(zip.messages ?? []);
        await page.take({ name: file.name, ...zip });
      }, OPENING_TAKES_LONG);
    });
  }

  async function read(file, limits) {
    try {
      return await readZip(file, limits);
    } catch (error) {
      const isKnown = error instanceof ZipRefused;
      if (!isKnown) console.error(error);
      const about = error.path ? ` ${isolated(error.path)}` : '';
      page.explain(isKnown ? error.message + about : NOT_OPENED);
      return null;
    }
  }

  function bring(messages) {
    const fit = messages.filter((it) => JSON.stringify(it).length <= LONGEST);
    brought = messages.length > 0 && {
      parts: inParts(fit),
      ahead: [],
      all: messages.length,
      stored: 0,
      known: 0,
      wrong: messages.length - fit.length,
    };
  }

  const left = () => brought.all - brought.stored - brought.known - brought.wrong;

  /** What became of the messages up to now. */
  function soFar() {
    const { stored, known, wrong } = brought;
    const sentences = [`${many(stored, 'message', 'messages')} came in.`];
    if (known > 0) sentences.push(`${many(known, 'was', 'were')} here already.`);
    if (left() > 0) sentences.push(`${many(left(), 'is', 'are')} left.`);
    if (wrong > 0) {
      sentences.push(
        `${many(wrong, 'was', 'were')} left out, because the contact form does not take such ` +
          'messages.',
      );
    }
    return sentences.join(' ');
  }

  function showMessages() {
    page.show('bring');
    find('[data-held]').textContent =
      `This zip also holds ${many(brought.all, 'message', 'messages')}.`;
    page.whenSent(takeIn, ADDING_TAKES_LONG);
  }

  /** Add the messages that are left. Pressed again, it goes on where it stopped. */
  async function takeIn() {
    const { parts } = brought;
    const bar = find('[data-progress]');
    bar.max = brought.all;
    bar.hidden = false;
    let saidAt = Date.now();
    while (parts.length > 0) {
      const { status, says } = await page.ask('POST', 'messages', {
        messages: parts[0],
      });
      if (status === 200) {
        brought.stored += says.stored;
        brought.known += says.known;
        parts.shift();
      } else if (says.error === 'wrong_messages') {
        leaveOut(says.wrong);
      } else {
        bar.hidden = true;
        if (status === 401) return page.signedOut();
        return page.explain(`${soFar()} ${isAnswer(status) ? problem(status) : GO_ON}`);
      }
      bar.value = brought.all - left();
      if (Date.now() - saidAt < MS_BETWEEN) continue;
      saidAt = Date.now();
      page.say(soFar());
    }
    bar.hidden = true;
    if (brought.ahead.length > 0) return sayAhead();
    page.keepNews(soFar());
    brought = null;
    return page.showSite();
  }

  /** Take the messages out of the first part that the site calls `wrong`. */
  function leaveOut(wrong) {
    const [part] = brought.parts;
    const fields = new Map(wrong.map((it) => [it.index, it.fields]));
    for (const [index, names] of fields) {
      // Only its time is wrong, because it is still to come.
      const isAhead =
        names.join() === 'created_at' && Date.parse(part[index].created_at) > Date.now();
      if (isAhead) brought.ahead.push(part[index]);
      else brought.wrong += 1;
    }
    const right = part.filter((_, index) => !fields.has(index));
    if (right.length > 0) brought.parts[0] = right;
    else brought.parts.shift();
  }

  /** Say that the messages with a time to come are left, and keep them for another try. */
  function sayAhead() {
    const { ahead } = brought;
    const last = ahead.reduce((most, it) => Math.max(most, Date.parse(it.created_at)), 0);
    brought.parts = inParts(ahead);
    brought.ahead = [];
    page.explain(
      `${soFar()} What is left is dated later than now, up to ${dateOf(last)}: perhaps the clock ` +
        'of the other site was wrong. You can add it after that time, or leave it out.',
    );
  }

  return {
    download,
    choose,
    forget,
    /** Whether a zip brought messages that nobody has decided about. */
    hasMessages: () => Boolean(brought),
    showMessages,
    leaveOut() {
      brought = null;
      return page.open();
    },
  };
}
