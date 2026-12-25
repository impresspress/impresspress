// The page with the messages of a site's contact form (`messages.rs`): asks
// for them once and shows them.
//
// A name, an address and a text are what a visitor wrote. Each is set as text,
// never as markup, and stands in a `<bdi>`, so that one written from right to
// left does not turn what is around it.
(() => {
  'use strict';

  const NONE = 'No messages yet. Send one with the form on the contact page, then come back here.';
  const NOT_READ = 'The messages could not be read. Reload this page to try again.';

  const SIGNED_OUT = 'You were signed out because this page was open for a while. ';
  const AGAIN = 'Open the messages again';

  const status = document.getElementById('dev-messages-status');
  const list = document.getElementById('dev-messages');

  const element = (tag, className, ...children) => {
    const made = document.createElement(tag);
    made.className = className;
    made.append(...children);
    return made;
  };
  const written = (text) => {
    const bdi = document.createElement('bdi');
    bdi.textContent = text;
    return bdi;
  };

  // A letter to `address` and nothing more: a `?` in it would begin what else
  // a `mailto:` can set, such as who gets a copy.
  const letterTo = (address) => {
    const at = address.lastIndexOf('@');
    const [name, host] = [address.slice(0, at), address.slice(at + 1)].map(encodeURIComponent);
    return `mailto:${name}@${host}`;
  };

  const shown = ({ name, email, message, created_at: sent }) => {
    const address = element('a', '', written(email));
    address.href = letterTo(email);
    const time = element('time', 'dev-message__time');
    time.dateTime = sent;
    time.textContent = new Date(sent).toLocaleString(undefined, {
      dateStyle: 'medium',
      timeStyle: 'short',
    });
    return element(
      'li',
      'dev-message',
      element('p', 'dev-message__from', element('strong', '', written(name)), ' ', address, ' ', time),
      element('p', 'dev-message__text', written(message))
    );
  };

  const read = async () => {
    const answer = await fetch('/b/contact/api/messages?limit=100', { cache: 'no-store' });
    // The page was opened with a session, so it ended since. Nobody was told a
    // password: the way back is the page that signs in by itself.
    if (answer.status === 401) {
      const again = element('a', '', AGAIN);
      again.href = '/b/dev/enter?to=messages';
      status.textContent = SIGNED_OUT;
      status.append(again);
      return;
    }
    if (!answer.ok) throw new Error(`HTTP ${answer.status}`);
    const { messages, total } = await answer.json();
    list.append(...messages.map(shown));
    if (messages.length === 0) status.textContent = NONE;
    else if (total > messages.length) {
      status.textContent = `Showing the newest ${messages.length} of ${total}.`;
    }
  };

  read().catch(() => {
    status.textContent = NOT_READ;
  });
})();
