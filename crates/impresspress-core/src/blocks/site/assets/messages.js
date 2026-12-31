// The messages of the contact form, in the owner's page (`site.js`).
//
// A name, an address and a text are what a stranger wrote. Each is set as text,
// never as markup, and stands in a <bdi>, so that one written from right to
// left does not turn what is around it.

import { dateOf, isAnswer, isolated, many, problem } from './words.js';

/** How many are shown at a time. */
const PAGE = 50;

const NONE =
  'There are no messages. When somebody sends one with your contact form, you find it here.';

const CAME_IN = 'New messages came in. Press "Look for new messages" to read them.';
const LONG = 'This message is long. Scroll inside its box to read all of it.';
const NO_OLDER = 'There are no older messages any more.';
const MAY_BE_GONE =
  'The site did not answer, so the message may already be deleted. Press "Delete the message" ' +
  'again: that is safe.';
const DELETING_TAKES_LONG =
  'This takes unusually long. You can go on waiting, or load this page again. That is safe: the ' +
  'list shows whether the message is still there.';

/**
 * Where the site has the messages that follow the message `last`, or the newest
 * ones: one more than are shown, which says that there are older ones.
 */
export function messagesBefore(last) {
  const query = new URLSearchParams({ limit: PAGE + 1 });
  if (last) {
    query.set('before', last.created_at);
    query.set('before_id', last.id);
  }
  return `messages?${query}`;
}

/** What the button that leads to the messages says, when `count` are new. */
export function readLabel(count) {
  const label = 'Read your messages';
  // The number and its word stay on one line.
  return count > 0 ? `${label} (${count > 99 ? '99+' : count}\u00a0new)` : label;
}

/**
 * A letter to `address` about the site at `host`, and nothing more. `null` for
 * an address with a character that separates two in a mail program, or that
 * nobody sees: it is shown, and is no link.
 */
export function letterTo(address, host) {
  const part = String.raw`[^\s\p{C},;:<>()[\]\\"@]+`;
  if (!new RegExp(`^${part}@${part}$`, 'u').test(address)) return null;
  const to = address.split('@').map(encodeURIComponent).join('@');
  return `mailto:${to}?subject=${encodeURIComponent(`Your message to ${host}`)}`;
}

/** How many messages there are, in a sentence. */
export function countOf(total) {
  if (total === 0) return NONE;
  return total === 1 ? '1 message.' : `${total} messages, the newest first.`;
}

/** The element `tag` with `children`: elements, or text that stays text. */
function element(document, tag, ...children) {
  const made = document.createElement(tag);
  made.append(...children);
  return made;
}

/**
 * Follow whether `text` is higher than its box, which a turned phone changes
 * too. Only then it says so, and the keyboard reaches it to scroll.
 *
 * Letters that reach out of their line make a box of any height overflow. So
 * the box must also have its largest height, and that it keeps with the padding
 * of `long`: what is long stays so while the window does, and the page rests.
 */
function followHeight(text, hint) {
  new ResizeObserver(() => {
    const largest = Math.floor(parseFloat(getComputedStyle(text).maxHeight));
    const isLong = text.offsetHeight >= largest && text.scrollHeight > text.clientHeight;
    hint.hidden = !isLong;
    text.classList.toggle('long', isLong);
    if (isLong) {
      text.tabIndex = 0;
      text.setAttribute('role', 'group');
      text.setAttribute('aria-label', 'The whole message');
    } else {
      for (const name of ['tabindex', 'role', 'aria-label']) text.removeAttribute(name);
    }
  }).observe(text);
}

/**
 * The button that deletes the message `id` of `name`. In its place comes a
 * question first, and so the finger that pressed it is not on the button that
 * says yes. That one calls `remove` with the question.
 */
function toDelete(document, { id, name }, remove) {
  const button = (label, press) => {
    const made = element(document, 'button', label);
    made.type = 'button';
    made.addEventListener('click', press);
    return made;
  };
  const inPlaceOf = (old, next) => {
    old.replaceWith(next);
    // The page stays where the finger is.
    next.focus({ preventScroll: true });
  };
  const whose = `Delete the message from ${isolated(name)}`;
  const first = button('Delete', () => inPlaceOf(first, question));
  first.className = 'quiet';
  first.setAttribute('aria-label', whose);
  const asks = element(document, 'p', `${whose}? This cannot be undone.`);
  asks.id = `delete-${id}`;
  const zip = 'If a zip that you made before holds it, adding its messages brings it back.';
  const about = element(document, 'p', zip);
  about.className = 'small';
  const keep = button('Keep the message', () => inPlaceOf(question, first));
  keep.className = 'quiet';
  const yes = button('Delete the message', () => remove(question));
  const question = element(document, 'div', asks, about, yes, keep);
  question.className = 'question';
  question.tabIndex = -1;
  question.setAttribute('role', 'group');
  question.setAttribute('aria-labelledby', asks.id);
  return first;
}

/** One message of the list. `isNew` marks it, and `remove` deletes it. */
function shown(document, host, sentIn, isNew, remove) {
  const { name, email, message, created_at: sent } = sentIn;
  const address = letterTo(email, host);
  const from = element(document, address ? 'a' : 'span', element(document, 'bdi', email));
  if (address) from.href = address;
  const time = element(document, 'time', dateOf(sent));
  time.dateTime = sent;
  const text = element(document, 'p', element(document, 'bdi', message));
  text.className = 'wrote';
  const hint = element(document, 'p', LONG);
  hint.className = 'small';
  hint.hidden = true;
  followHeight(text, hint);
  const item = element(
    document,
    'li',
    element(document, 'h2', element(document, 'bdi', name)),
    element(document, 'p', from),
    element(document, 'p', time),
    hint,
    text,
    toDelete(document, sentIn, (question) => remove(item, question)),
  );
  if (isNew) {
    const mark = element(document, 'p', 'New');
    mark.className = 'new';
    item.prepend(mark);
  }
  // So that the first of the older ones can be gone to.
  item.tabIndex = -1;
  return item;
}

/**
 * Fill the state `messages` with the `first` answer, and with older messages
 * when they are asked for. `refused` says what became of a request that brought
 * no messages, and the other functions are the page's. A message is marked as
 * new when the site has not marked it as seen, or has done so after the moment
 * `since`, when the owner came to the list.
 */
export function showMessages(page) {
  const { document, host, find, ask, change, say, explain, refused, signedOut, marks, since } =
    page;
  const list = find('[data-messages]');
  const older = find('[data-older]');
  let total;
  // The last one here, also when it is deleted: the older ones follow it.
  let last;

  function count(now) {
    total = now;
    const isMore = total > 0 && list.children.length === 0;
    find('[data-count]').textContent = isMore
      ? `${many(total, 'more message', 'more messages')}.`
      : countOf(total);
  }

  /** Add the messages of an answer, which follow the last one here. The first of them. */
  function add(answer) {
    const messages = answer.messages.slice(0, PAGE);
    const items = messages.map((it) => {
      const isNew = it.seen_at === null || it.seen_at >= since;
      return shown(document, host, it, isNew, (...of) => remove(it, ...of));
    });
    list.append(...items);
    last = messages.at(-1);
    count(answer.total);
    if (answer.messages.length <= PAGE) older.remove();
    // Only these: the others are still new. When the site does not hear it,
    // these are too the next time.
    const ids = messages.filter((it) => it.seen_at === null).map((it) => it.id);
    if (ids.length > 0) marks(ask('POST', 'seen', { ids }));
    return items[0];
  }

  /** Delete the message, whose `item` has the `question` that was answered. */
  function remove({ id, name }, item, question) {
    return change(async () => {
      const { status, says } = await ask('DELETE', `messages/${encodeURIComponent(id)}`);
      if (status === 401) return signedOut();
      if (status !== 200) {
        explain(isAnswer(status) ? problem(status) : MAY_BE_GONE);
        question.focus({ preventScroll: true });
        return isAnswer(status);
      }
      const next = item.nextElementSibling ?? item.previousElementSibling ?? find('h1');
      item.remove();
      // It can have been gone already, and `total` can know that or not.
      const cameIn = says.total > total - (says.deleted ? 1 : 0);
      count(says.total);
      // What was done comes first: a name can be long.
      explain(`Deleted: the message from ${isolated(name)}.${cameIn ? ` ${CAME_IN}` : ''}`);
      next.focus();
    }, DELETING_TAKES_LONG);
  }

  older.addEventListener('click', async () => {
    older.disabled = true;
    say('One moment…');
    const { status, says } = await ask('GET', messagesBefore(last));
    if (status === null) return;
    older.disabled = false;
    if (status !== 200) return refused(status);
    const known = total;
    const next = add(says);
    if (next) say(says.total > known ? CAME_IN : '');
    else say(NO_OLDER);
    (next ?? find('h1')).focus();
  });

  add(page.first);
}
