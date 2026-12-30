// The messages of the contact form, in the owner's page (`site.js`).
//
// A name, an address and a text are what a stranger wrote. Each is set as text,
// never as markup, and stands in a <bdi>, so that one written from right to
// left does not turn what is around it.

/** How many are shown at a time. */
const PAGE = 50;

const NONE = 'No messages yet. When somebody sends one with your contact form, you find it here.';

const CAME_IN = 'New messages came in. Press "Look for new messages" to read them.';
const LONG = 'This message is long. Scroll inside its box to read all of it.';
const CHANGED = 'The list has changed. Press "Look for new messages" to read it again.';

/** Where the site has `limit` messages after the first `offset`, newest first. */
export const messagesFrom = (offset, limit = PAGE) => `messages?limit=${limit}&offset=${offset}`;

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

/** When a message was sent, where and how the reader tells the time. */
export function whenSent(time) {
  return new Date(time).toLocaleString(undefined, {
    dateStyle: 'long',
    timeStyle: 'short',
  });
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

/** One message of the list. */
export function shown(document, host, { name, email, message, created_at: sent }) {
  const address = letterTo(email, host);
  const from = element(document, address ? 'a' : 'span', element(document, 'bdi', email));
  if (address) from.href = address;
  const time = element(document, 'time', whenSent(sent));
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
  );
  // So that the first of the older ones can be gone to.
  item.tabIndex = -1;
  return item;
}

/**
 * Fill the state `messages` with the `first` answer, and with older messages
 * when they are asked for. `ask` and `say` are the page's; `refused` says what
 * became of a request that brought no messages.
 */
export function showMessages({ document, host, find, ask, say, refused, first }) {
  const list = find('[data-messages]');
  const older = find('[data-older]');
  let count = 0;
  let last;

  /** Add `messages`, which follow the last one here. The first of them. */
  function add(messages) {
    const items = messages.map((it) => shown(document, host, it));
    list.append(...items);
    count += messages.length;
    last = messages.at(-1)?.id ?? last;
    return items[0];
  }

  /**
   * The messages after the last one here, and how many there are in all. What
   * came in meanwhile is above it and has pushed it down, so it is looked for
   * from where it was. No `after`: it is not there any more.
   */
  async function afterLast() {
    let from = count - 1;
    let after;
    for (;;) {
      const answer = await ask('GET', messagesFrom(from, PAGE + 1));
      if (answer.status !== 200) return answer;
      const { messages, total } = answer.says;
      const at = messages.findIndex((it) => it.id === last);
      if (after || at >= 0) after = messages.slice(at + 1);
      from += messages.length;
      const isEnd = messages.length === 0 || from >= total;
      if (after?.length || isEnd) return { status: 200, after, total, isEnd };
    }
  }

  older.addEventListener('click', async () => {
    older.disabled = true;
    say('One moment…');
    const { status, after, total, isEnd } = await afterLast();
    if (status === null) return;
    older.disabled = false;
    if (status !== 200) return refused(status);
    if (!after) return say(CHANGED);
    find('[data-count]').textContent = countOf(total);
    if (isEnd) older.remove();
    say(total > first.total ? CAME_IN : '');
    add(after)?.focus();
  });

  add(first.messages);
  find('[data-count]').textContent = countOf(first.total);
  if (count >= first.total) older.remove();
}
