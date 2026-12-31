// The page about going online (`online.rs`): puts the lines for the system of
// this browser first, says on a phone or tablet that a computer is needed, and
// copies the lines.
(() => {
  'use strict';

  const COPIED = 'Copied.';
  const NOT_COPIED = 'Your browser did not let this page copy. The lines are selected: copy them yourself.';

  const find = (id) => document.getElementById(id);

  // The package for a browser's system, 'phone' for a device the program does
  // not run on, or nothing where it cannot be told. An iPad says it is a Mac,
  // and no Mac has a screen to touch. No browser tells an Apple chip from an
  // Intel processor.
  const systemOf = ({ userAgent, maxTouchPoints }) => {
    const mac = userAgent.includes('Macintosh');
    if (/Android|iPhone|iPad|Mobi/.test(userAgent) || (mac && maxTouchPoints > 1)) return 'phone';
    if (mac) return 'darwin-arm64';
    if (userAgent.includes('Windows')) return 'windows-amd64';
    return userAgent.includes('Linux') ? 'linux-amd64' : null;
  };

  // A page that could not say where the site can go has none of this.
  if (!find('online-steps')) return;

  const system = systemOf(navigator);
  if (system === 'phone') {
    find('online-phone').hidden = false;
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
      getSelection().selectAllChildren(lines);
      status.textContent = NOT_COPIED;
    }
  });
})();
