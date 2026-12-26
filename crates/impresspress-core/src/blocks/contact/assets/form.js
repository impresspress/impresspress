// The contact form of a page that holds these two lines, which stay as they are:
//
//   <impresspress-contact-form><a href="/b/contact/form">Send us a message</a></impresspress-contact-form>
//   <script src="/b/contact/form.js" defer></script>
//
// The form is drawn in an open shadow root, so nothing of the page reaches
// into it but the font and the text colour. A page that wants another look
// styles the parts: form, label, field, button, status. Where this script
// does not run, the link leads to a page with the same form.
(() => {
  'use strict';

  const NAME = 'impresspress-contact-form';
  // A page may hold the script twice; a name can be defined once.
  if (customElements.get(NAME)) return;

  const SEND = 'Send message';
  const SENT = 'Thank you. Your message was sent.';
  const ON_DRAFT = 'This site is a draft, so the message stayed in this browser.';
  const UNDER_BAR = 'Open Messages in the bar at the bottom to read it.';
  const NOT_SENT = 'Your message was not sent. Please check your connection and try again.';
  const ENOUGH = 'That is enough messages for now. Please try again in an hour.';
  const TOO_LONG = 'Your message is too long. Please keep it under 4,000 characters.';

  // The text takes the colours of the page, so the lines and the ground do too.
  const CSS = `
    :host { display: block; }
    :host([hidden]) { display: none; }
    form { display: grid; gap: 1em; max-width: 36em; text-align: start; }
    .field { display: grid; gap: 0.3em; }
    input, textarea, button {
      box-sizing: border-box;
      padding: 0.6em 0.75em;
      border: 1px solid currentColor;
      border-radius: 0.4em;
      background: transparent;
      color: inherit;
      font: inherit;
      font-size: max(1em, 16px); /* a phone zooms into a field with smaller text */
    }
    input, textarea { width: 100%; }
    textarea { min-height: 9em; resize: vertical; }
    button { justify-self: start; padding-inline: 1.5em; cursor: pointer; }
    button[aria-disabled] { opacity: 0.6; cursor: default; }
    [aria-invalid] { box-shadow: inset 0 0 0 2px currentColor; }
    /* White, and black around it: one of the two shows on any page. The text
       colour would not do, as it is made for the ground inside the button.
       \`!important\` keeps the black where the page gives the part a shadow. */
    :focus-visible {
      outline: 2px solid #fff;
      outline-offset: 0;
      box-shadow: 0 0 0 4px #000 !important;
    }
    [aria-invalid]:focus-visible { box-shadow: 0 0 0 4px #000, inset 0 0 0 2px currentColor !important; }
    p { margin: 0; }
  `;

  // One sheet for every form on the page. It holds under a policy that forbids
  // inline styles too. A browser that cannot construct one (Safari before 16.4)
  // gets a <style> in each form instead.
  let sheet;
  if ('adoptedStyleSheets' in document) {
    sheet = new CSSStyleSheet();
    sheet.replaceSync(CSS);
  }

  const make = (tag, attributes, ...children) => {
    const element = document.createElement(tag);
    for (const [name, value] of Object.entries(attributes)) element.setAttribute(name, value);
    element.append(...children);
    return element;
  };

  // A label and its field.
  const labelled = (text, field) =>
    make('div', { class: 'field' }, make('label', { part: 'label', for: field.id }, text), field);

  // What to say about a field the server refused.
  const complaint = {
    name: (typed) =>
      typed.trim() ? 'Your name is too long. Please keep it under 100 characters.' : 'Please fill in your name.',
    email: () => 'Please fill in a valid e-mail address.',
    message: (typed) => (typed.trim() ? TOO_LONG : 'Please write a message.'),
  };

  // Post what was typed. Resolves to whether it was taken, what to say, and
  // the names of the fields that is about.
  const post = async (typed) => {
    try {
      const answer = await fetch('/b/contact/api/messages', {
        method: 'POST',
        headers: { Accept: 'application/json' },
        body: new URLSearchParams(typed),
      });
      if (answer.status === 201) return { taken: true, say: SENT, wrong: [] };
      if (answer.status === 429) return { say: ENOUGH, wrong: [] };
      if (answer.status === 413) return { say: TOO_LONG, wrong: ['message'] };
      if (answer.status === 400) {
        const { fields: wrong } = await answer.json();
        const say = wrong.map((name) => complaint[name](typed[name])).join(' ');
        if (say) return { say, wrong };
      }
    } catch {
      // No connection, or an answer that is not the form's.
    }
    return { say: NOT_SENT, wrong: [] };
  };

  class ContactForm extends HTMLElement {
    constructor() {
      super();
      const makeField = (tag, name, attributes) =>
        make(tag, { part: 'field', id: name, name, 'aria-required': 'true', ...attributes });
      const fields = {
        name: makeField('input', 'name', { type: 'text', autocomplete: 'name' }),
        email: makeField('input', 'email', { type: 'email', autocomplete: 'email' }),
        message: makeField('textarea', 'message', { rows: '6' }),
      };

      const button = make('button', { part: 'button', type: 'submit' }, SEND);
      const status = make('p', { part: 'status', id: 'status', role: 'status' });
      // `novalidate`: what is wrong is said once, by the server's rules.
      const form = make(
        'form',
        { part: 'form', novalidate: '' },
        labelled('Your name', fields.name),
        labelled('Your e-mail address', fields.email),
        labelled('Your message', fields.message),
        button,
        status,
      );

      let sending = false;
      form.addEventListener('submit', async (event) => {
        event.preventDefault();
        if (sending) return;
        sending = true;
        button.textContent = 'Sending…';
        button.setAttribute('aria-disabled', 'true');
        status.textContent = '';
        for (const field of Object.values(fields)) {
          field.removeAttribute('aria-invalid');
          field.removeAttribute('aria-describedby');
        }

        const typed = {
          name: fields.name.value,
          email: fields.email.value,
          message: fields.message.value,
        };
        const { taken, say, wrong } = await post(typed);

        if (taken) {
          // What was typed since then was not sent, so it stays.
          for (const [name, field] of Object.entries(fields)) {
            if (field.value === typed[name]) field.value = '';
          }
        }
        // The bar over a draft defines this name, and says whether it is drawn: in
        // the workspace's preview it is not. A mark in the page itself would go
        // online with a copy of it.
        const bar = taken && customElements.get('impresspress-draft-bar');
        status.textContent = [say, bar && ON_DRAFT, bar && bar.drawn && UNDER_BAR].filter(Boolean).join(' ');
        // In the next frame: Firefox first scrolls back to a field that has the
        // focus and was emptied.
        requestAnimationFrame(() => status.scrollIntoView({ block: 'nearest' }));
        for (const name of wrong) {
          fields[name].setAttribute('aria-invalid', 'true');
          fields[name].setAttribute('aria-describedby', 'status');
        }
        button.textContent = SEND;
        button.removeAttribute('aria-disabled');
        sending = false;
      });

      const root = this.attachShadow({ mode: 'open' });
      if (sheet) root.adoptedStyleSheets = [sheet];
      else root.append(make('style', {}, CSS));
      root.append(form);
    }
  }

  customElements.define(NAME, ContactForm);
})();
