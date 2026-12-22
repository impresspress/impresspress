// The shared admin/portal chrome's browser behaviour, in load order.
//
// One file, one `<script src>`, one manifest hash. These four sections used
// to be four Rust raw strings inlined into the bottom of every rendered page
// (`ui::assets::{palette_js, drawer_js, toast_js, modal_js}`) -- 196 lines
// re-sent uncached on every request, and unreachable to a linter, a
// formatter or a source map. They are concatenated here in exactly the order
// the page used to emit them, so behaviour is unchanged:
//
//   1. command palette  (was emitted by `ui::Page::render`)
//   2. mobile drawer    (was emitted by `ui::Page::render`)
//   3. toasts           (was emitted by `ui::layout::page`)
//   4. modals           (was emitted by `ui::layout::page`)
//   5. htmx after-success effects (never inline; appended after section 4)
//   6. list search: stale responses, announcement, focus after Clear (never
//      inline; appended after section 5)
//
// Sections 1, 2, 4 and 5 are IIFEs with their own idempotence guards. Section
// 3's `showToast` listener and section 6's two listeners are deliberately NOT
// wrapped: they bind `document.body` directly and declare nothing. The htmx error listeners that follow it ARE
// wrapped, because the three of them share one `toast()` helper and a shared
// helper at the top level of this file would be a global. Section 4 was
// unwrapped too until the pages
// stopped calling `openModal`/`closeModal` from `onclick` attributes; it now
// owns the shared delegated-action listener, and its only globals are the
// `impresspress*` functions a block's own script calls. The rule
// and the vocabulary are documented at the head of that section.
//
// The page loads this with `defer` from `<head>`, so the whole file runs
// after parsing and every element these sections look for already exists --
// the same guarantee their old end-of-body placement gave them.
//
// What `defer` does NOT preserve is *when* that happens. The four inline
// scripts ran during parse, in the same document, with no network. This one
// waits on a fetch, and on a cold cache -- or on an `embed-assets`-off build
// streaming it from object storage -- that fetch is a real round trip.
// Nothing in here paints, so the delay is mostly invisible -- the palette
// trigger, the drawer control and the modal handlers are simply inert until
// it lands, where before they worked as soon as the parser passed them --
// with one visible exception: the palette's platform swap in section 1
// rewrites a server-rendered glyph. See the note there.

// --- 1. command palette ---
(function () {
  if (window.__cmdkInit) return;
  window.__cmdkInit = true;
  const el = document.getElementById('cmdk');
  if (!el) return;
  const input = document.getElementById('cmdk-input');
  const list = document.getElementById('cmdk-list');

  const items = () => Array.from(list.querySelectorAll('.palette__item'));
  let selected = 0;

  // The input is an ARIA combobox (see `ui/palette.rs`): focus never leaves
  // it, so the selected option is announced through `aria-activedescendant`,
  // which must name the option that carries `aria-selected="true"` -- or be
  // absent when the filter leaves nothing to select.
  function select(option) {
    if (option) {
      option.setAttribute('aria-selected', 'true');
      input.setAttribute('aria-activedescendant', option.id);
    } else {
      input.removeAttribute('aria-activedescendant');
    }
  }

  function open() {
    el.dataset.open = 'true';
    el.setAttribute('aria-hidden', 'false');
    input.value = '';
    apply('');
    requestAnimationFrame(() => input.focus());
  }
  function close() {
    el.dataset.open = 'false';
    el.setAttribute('aria-hidden', 'true');
  }
  function visibleItems() { return items().filter(i => !i.classList.contains('is-hidden')); }

  function apply(query) {
    const q = query.trim().toLowerCase();
    items().forEach(i => {
      const k = (i.dataset.keywords || '').toLowerCase();
      const match = !q || k.includes(q);
      i.classList.toggle('is-hidden', !match);
      i.setAttribute('aria-selected', 'false');
    });
    const vis = visibleItems();
    selected = 0;
    select(vis[0]);
  }

  function move(delta) {
    const vis = visibleItems();
    if (!vis.length) return;
    vis[selected]?.setAttribute('aria-selected', 'false');
    selected = (selected + delta + vis.length) % vis.length;
    select(vis[selected]);
    vis[selected].scrollIntoView({ block: 'nearest' });
  }

  function activate() {
    const vis = visibleItems();
    const sel = vis[selected];
    if (!sel?.dataset.href) return;
    if (sel.dataset.external === 'true') {
      window.open(sel.dataset.href, '_blank', 'noopener,noreferrer');
    } else {
      window.location.assign(sel.dataset.href);
    }
  }

  // Hotkeys
  document.addEventListener('keydown', (e) => {
    const isMod = e.metaKey || e.ctrlKey;
    if (isMod && e.key.toLowerCase() === 'k') { e.preventDefault(); open(); return; }
    if (el.dataset.open !== 'true') return;
    if (e.key === 'Escape') { e.preventDefault(); close(); }
    else if (e.key === 'ArrowDown') { e.preventDefault(); move(1); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); move(-1); }
    else if (e.key === 'Enter') { e.preventDefault(); activate(); }
  });

  // Click triggers
  document.addEventListener('click', (e) => {
    const t = e.target.closest('[data-action]');
    if (!t) return;
    if (t.dataset.action === 'palette-open') { e.preventDefault(); open(); }
    if (t.dataset.action === 'palette-close') { e.preventDefault(); close(); }
  });

  // The desktop trigger's shortcut hint defaults to the Mac glyph; swap to
  // Ctrl elsewhere so the advertised key matches what the keydown handler
  // above accepts. Only that decorative `kbd` hint changes: the button's
  // label ("Search" + icon) and the mobile header's trigger (an icon) are
  // platform-neutral and server-rendered, so nothing a visitor reads or
  // taps depends on this script having run. The hint sits at the end of a
  // desktop-only button, so the swap can at most widen that button.
  if (!/Mac|iPhone|iPad|iPod/.test(navigator.platform || '')) {
    document.querySelectorAll('.topbar__palette-cmd').forEach((n) => { n.textContent = 'Ctrl'; });
  }

  // Linked table rows (`.data-table__row--linked`) style as clickable; make
  // the whole row actually navigate via its row-href anchor, unless the
  // click landed on an interactive element of its own.
  document.addEventListener('click', (e) => {
    const row = e.target.closest('.data-table__row--linked');
    if (!row || e.target.closest('a, button, input, select, label, textarea')) return;
    const anchor = row.querySelector('.data-table__row-href a');
    if (anchor) anchor.click();
  });

  // Item click → navigate
  list.addEventListener('click', (e) => {
    const item = e.target.closest('.palette__item');
    if (!item?.dataset.href) return;
    if (item.dataset.external === 'true') {
      window.open(item.dataset.href, '_blank', 'noopener,noreferrer');
    } else {
      window.location.assign(item.dataset.href);
    }
  });

  input.addEventListener('input', (e) => apply(e.target.value));

  // Keyboard scrolling for the app shell. The document never scrolls (the
  // .shell grid is 100vh; .shell__body is the real scroller), so with no
  // focused element PageDown/PageUp/Space/Home/End/arrows would silently do
  // nothing. Registered after the palette handler above, so an open palette
  // (which preventDefaults its own keys) wins. Only fires when the event
  // target is the page itself — typing in fields and focused widgets keep
  // their native behavior.
  document.addEventListener('keydown', (e) => {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.target !== document.body && e.target !== document.documentElement) return;
    const scroller = document.querySelector('.shell__body');
    if (!scroller) return;
    const pageStep = scroller.clientHeight * 0.9;
    const lineStep = 40;
    let dy;
    switch (e.key) {
      case 'PageDown': dy = pageStep; break;
      case 'PageUp': dy = -pageStep; break;
      case ' ': dy = e.shiftKey ? -pageStep : pageStep; break;
      case 'ArrowDown': dy = lineStep; break;
      case 'ArrowUp': dy = -lineStep; break;
      case 'Home': scroller.scrollTo({ top: 0 }); e.preventDefault(); return;
      case 'End': scroller.scrollTo({ top: scroller.scrollHeight }); e.preventDefault(); return;
      default: return;
    }
    scroller.scrollBy({ top: dy });
    e.preventDefault();
  });
})();

// --- 2. mobile sidebar drawer ---
(function () {
  if (window.__drawerInit) return;
  window.__drawerInit = true;
  var body = document.body;
  function open() { body.setAttribute('data-drawer-open', 'true'); }
  function close() { body.removeAttribute('data-drawer-open'); }
  document.addEventListener('click', function (e) {
    var t = e.target;
    if (!(t instanceof Element)) return;
    var actEl = t.closest('[data-action]');
    var action = actEl ? actEl.getAttribute('data-action') : null;
    if (action === 'drawer-open') { open(); e.preventDefault(); return; }
    if (action === 'drawer-close') { close(); e.preventDefault(); return; }
    if (body.hasAttribute('data-drawer-open') && t.closest('.sidebar a')) {
      close();
    }
  });
  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && body.hasAttribute('data-drawer-open')) {
      close();
    }
  });
})();

// --- 3. toast notifications (htmx HX-Trigger channel) ---
document.body.addEventListener("showToast", function(e) {
    var d = e.detail || {};
    var c = document.getElementById("toast-container");
    if (!c) return;
    var t = document.createElement("div");
    var kind = ["success", "error", "warning", "info"].indexOf(d.type) >= 0 ? d.type : "info";
    t.className = "toast toast-" + kind;
    var message = document.createElement("span");
    message.textContent = String(d.message || "");
    // An error interrupts; anything else waits its turn in the container's
    // polite `role="status"` region (`ui::layout::page`).
    if (kind === "error") t.setAttribute("role", "alert");
    var dismiss = document.createElement("button");
    dismiss.className = "toast-dismiss";
    dismiss.type = "button";
    dismiss.setAttribute("aria-label", "Dismiss");
    dismiss.textContent = "×";
    dismiss.addEventListener("click", function() { t.remove(); });
    t.appendChild(message);
    t.appendChild(dismiss);
    // While a modal is open the container is inside it (section 4), which is
    // what keeps the toast out of the inert page behind the modal.
    c.appendChild(t);
    setTimeout(function() { t.remove(); }, 4000);
});

// --- 3b. focus a field (htmx HX-Trigger channel) ---
// A form whose refusal is swapped into a result slot beside its fields names
// the field the refusal is about: `HX-Trigger: {"focusField": {"id": "…"}}`.
// The field gets focus (and its text is selected, so retyping replaces it)
// and `aria-invalid`, which the field drops again the next time it is edited.
// The refusal itself is the slot's `role="alert"`, announced on insertion.
// Used by `auth_ui::api::change_password::refused`.
document.body.addEventListener("focusField", function (e) {
    var d = e.detail || {};
    var field = document.getElementById(String(d.id || ""));
    if (!field || typeof field.focus !== "function") return;
    field.setAttribute("aria-invalid", "true");
    field.focus();
    if (typeof field.select === "function") field.select();
});
document.addEventListener("input", function (e) {
    var t = e.target;
    if (t instanceof Element && t.getAttribute("aria-invalid") === "true") {
        t.removeAttribute("aria-invalid");
    }
});

// A refused htmx request must not be SILENT.
//
// htmx 2.0.4's default `responseHandling` is
// `[{code:"204",swap:false},{code:"[23]..",swap:true},{code:"[45]..",swap:false,error:true}]`:
// a 4xx/5xx is deliberately not swapped, and htmx raises `htmx:responseError`
// instead. Nothing in this tree listened for it, so every refusal on every
// shelled page rendered as nothing happening at all — no swap, no message, the
// modal sitting open unchanged. To the operator that is indistinguishable from
// the request having worked, or from the 500 a refusal used to be, which is
// exactly what the 2026-09-10 audit of the live server was about: a duplicate
// variable key now answers a correct 409, and without this listener the correct
// 409 would look the same as the wrong 500 did.
//
// One listener, not one per form. Invisible 4xx is a property of the whole
// admin SSR surface, so the fix belongs on the shared channel rather than in an
// `hx-on--after-request` attribute copied onto each control — which is what
// `blocks/products/pages.rs` had to do before this existed.
//
// The body is the `{"error": "<Code>", "message": "<text>"}` envelope
// `wafer_block::http_codec` renders for every error terminal, and `message` is
// the sentence written for the operator. Everything else is a fallback, ending
// in one that at least names the status: an empty toast is the same silence
// this listener exists to remove.
//
// `htmx:responseError` covers only the half where a response ARRIVED — in
// htmx 2.0.4 it is fired from `handleAjaxResponse` and nowhere else. A request
// that never reached the server takes a different path entirely: `xhr.onerror`
// fires `htmx:sendError` and `xhr.ontimeout` fires `htmx:timeout`, each after an
// `htmx:afterRequest` whose `detail.successful` was never assigned (it is set
// only inside `handleAjaxResponse`). Both are covered below, with their own
// wording — there is no status and no body to report, and "request failed"
// would not tell the operator the thing that matters, which is that nothing was
// sent and retrying is the right move.
//
// `htmx:sendAbort` is deliberately NOT covered. An abort is the page's own
// doing — `hx-sync` superseding an in-flight request, a navigation away — so
// toasting it would manufacture noise on exactly the pages that abort most,
// and nothing in this tree aborts a request a person is waiting on.
//
// One page can issue MANY requests without a person asking for any of them,
// and when they all fail they all fail the same way. `blocks/llm/ui.rs` renders
// a status badge per model with `hx-trigger="load"`, so an admin opening that
// page with twenty configured models and an unreachable backend would get
// twenty identical toasts stacked, each sitting for four seconds.
//
// So an AUTO-TRIGGERED repeat collapses, and a repeat a PERSON asked for never
// does. Those are two different facts. Twenty badges loading themselves and
// failing is one thing that went wrong, reported twenty times; an operator who
// clicks a button, reads the toast, and clicks again is telling the page they
// want another answer, and suppressing that is the "nothing happened" silence
// this listener exists to remove.
//
// `detail.requestConfig.triggeringEvent` is the discriminator, and `isTrusted`
// is what makes it readable without guessing at htmx's internals: only the
// browser sets `isTrusted` on an event it dispatched because of a real user
// action. `hx-trigger="load"` and `hx-trigger` polling issue their request with
// no event at all (htmx's `loadImmediately`/`doPoll` call the issuer with just
// the element), and htmx's own synthetic triggers — `intersect` for
// `hx-trigger="revealed"`, `hx:poll:trigger` — carry an event it constructed,
// which is untrusted. A missing `requestConfig` means htmx did not say, and
// "could not tell" must not become "suppress": it shows.
//
// The key is NOT the message text. Every 500 in the tree is
// `wafer_block::response::err_internal`, which mints a fresh 8-byte correlation
// id per call and renders `Internal server error (ref: <hex>)` — so those
// twenty badges produce twenty DIFFERENT strings and text-keyed suppression
// does nothing for the exact case it was written for. The key is the status,
// the envelope's `error` code, and the message with its trailing `(ref: …)`
// removed; the ref still appears in the toast, because it is what an operator
// quotes into a support ticket. `blocks/errors.rs`'s
// `two_internal_errors_differ_only_by_the_correlation_ref` pins that shape from
// a real rendered response.
//
// The window is a sliding one: an auto-triggered repeat resets it, so a page
// polling a broken endpoint every two seconds toasts once and then stays quiet
// while it goes on failing, rather than re-toasting forever. It is a little
// longer than the toast's own four-second dismissal, so a duplicate cannot
// arrive just as its twin disappears and read as a second, separate failure.
//
// `data-error-label` names the CONTROL. A generic "Request failed (502)" tells
// an operator nothing about which of the Archive and Deactivate buttons on
// `blocks/products/pages.rs`'s payment-link rows just failed, or whether
// anything was written — which is what the per-button `hx-on--after-request`
// this listener replaced used to say. A control that carries the attribute
// lends its sentence to every failure it causes; the server's own message still
// wins when there is one, because it is more specific than either.
//
// Wrapped, unlike the `showToast` listener above it, because the three
// listeners share these helpers and the suppression state, and none of them may
// become a global.
(function () {
    if (window.__htmxErrorToastInit) return;
    window.__htmxErrorToastInit = true;

    var DEDUPE_WINDOW_MS = 5000;
    var lastShownAt = new Map();

    // Whether a person asked for this request. See the note above on
    // `isTrusted`; "could not tell" answers true, because silence is the
    // failure mode worth avoiding.
    function userInitiated(detail) {
        var config = detail && detail.requestConfig;
        if (!config) return true;
        var event = config.triggeringEvent;
        return !!event && event.isTrusted === true;
    }

    // The element that made the request, for `data-error-label`. htmx puts it
    // on the request config; the bubbled event's target is the same element and
    // is the fallback for a detail that carries no config.
    function label(e) {
        var config = e.detail && e.detail.requestConfig;
        var element = (config && config.elt) || e.target;
        if (!element || typeof element.closest !== "function") return "";
        var labelled = element.closest("[data-error-label]");
        return labelled ? labelled.getAttribute("data-error-label") || "" : "";
    }

    // `Internal server error (ref: a1b2…)` and the next one differ only in the
    // ref, and for suppression they are the same failure.
    function withoutRef(message) {
        return message.replace(/\s*\(ref:[^)]*\)\s*$/, "");
    }

    function show(message, key, fromUser) {
        var now = Date.now();
        // Forget anything past the window first, so a long-lived page cannot
        // accumulate one entry per distinct failure it has ever seen.
        lastShownAt.forEach(function (at, seen) {
            if (now - at > DEDUPE_WINDOW_MS) lastShownAt.delete(seen);
        });
        var suppressed = !fromUser && lastShownAt.has(key);
        // Recorded either way: a toast a person asked for still starts the
        // window, so the auto-triggered repeats behind it stay quiet.
        lastShownAt.set(key, now);
        if (suppressed) return;
        document.body.dispatchEvent(new CustomEvent("showToast", {
            detail: { type: "error", message: message }
        }));
    }

    document.body.addEventListener("htmx:responseError", function(e) {
        var xhr = (e.detail && e.detail.xhr) || {};
        var text = typeof xhr.responseText === "string" ? xhr.responseText : "";
        var status = xhr.status || 0;
        var message = "";
        var code = "";
        // Parsed only when the body LOOKS like that envelope. A refusal
        // rendered as an HTML error page is also a 4xx, and putting a whole
        // document through `textContent` into a toast is worse than not
        // toasting at all.
        if (text.replace(/^\s+/, "").charAt(0) === "{") {
            try {
                var body = JSON.parse(text);
                if (body && typeof body.message === "string") { message = body.message; }
                if (body && typeof body.error === "string") { code = body.error; }
            } catch (err) { /* not the envelope after all; fall through */ }
        }
        if (!message) {
            // No usable message: name the control if it named itself, and the
            // status either way, so the operator has both something to act on
            // and something to report.
            var control = label(e);
            var subject = control || "Request failed";
            message = status ? subject + " (" + status + ")" : subject;
        }
        show(message, status + "|" + code + "|" + withoutRef(message), userInitiated(e.detail));
    });

    document.body.addEventListener("htmx:sendError", function(e) {
        var control = label(e);
        show(
            control
                ? control + " — the server could not be reached."
                : "Could not reach the server. Check your connection and try again.",
            "sendError|" + control,
            userInitiated(e.detail)
        );
    });

    document.body.addEventListener("htmx:timeout", function(e) {
        var control = label(e);
        show(
            control
                ? control + " — the server did not answer in time."
                : "The server did not answer in time. Try again.",
            "timeout|" + control,
            userInitiated(e.detail)
        );
    });
})();

// --- 4. modals, and the shared delegated-action listener ---
//
// Everything a modal does lives in this one IIFE, so `openModal`/`closeModal`
// are no longer globals. They had to be, because pages spelled their controls
// as `onclick="openModal('create-role')"` attributes. Those are gone; the only
// other callers are the htmx `HX-Trigger` response-header channel and a
// block's own script, both through the `openModal`/`closeModal` events below.
//
// ## Modals
//
// A modal is the native `<dialog class="modal">` `components::modal` renders
// (`ui/components/modal.rs`), opened with `showModal()`. The browser makes the
// page behind it inert, puts it in the top layer and closes it on Esc (the
// `cancel` → `close` events). What this section adds:
//
// - Focus goes back where it came from. The opener is the focused control at
//   the moment of opening — or, for a modal an htmx request answered with, the
//   element that issued that request when nothing kept focus (a click on a
//   card that is not itself focusable). When the modal closes, the opener gets
//   focus back. The request the modal made can re-render the page behind it
//   and swap out the very control that opened it, so the replacement is looked
//   for, in order: the element now carrying the opener's `id` (the row Edit
//   buttons an htmx-loaded modal is opened from carry a stable one), then a
//   `data-action="modal-open"` trigger naming the same modal, then the page's
//   `main#content` (a Tab stop), so focus is never left on nothing. That
//   re-render can also take the OPEN dialog out of the document (a form whose
//   target is `#content`, which holds the modal), which closes it without a
//   `close` event; `htmx:afterSwap` notices that too.
// - Tab wraps. `showModal()` keeps the page inert but lets Tab leave the
//   dialog for the browser's own UI; for a modal the APG pattern keeps it in.
// - Toasts live in the open modal. `showModal()` makes everything outside the
//   dialog inert — the toast container included: a toast drawn there is out of
//   the accessibility tree (never announced), and a click on its × lands on
//   the dialog outside its box. Every refusal of a modal's form comes back as
//   a toast, so while a modal is open `#toast-container` is moved INTO the
//   topmost open dialog, and back to `<body>` when none is open. The element
//   is held by reference, so an htmx swap that takes the open dialog away
//   takes the container with it only until `htmx:afterSwap` puts it back —
//   with the toast the same response raised still in it.
// - A click on the backdrop closes a modal of reference content (no form) — a
//   click whose press AND release both landed on the dialog element itself
//   outside its box. A modal with a form is never closed from the backdrop:
//   a stray click beside the box would throw away what was typed, and the
//   form has three deliberate ways out (Esc, Close, Cancel). Esc keeps
//   closing a form modal whatever it holds: it is a deliberate key, the
//   platform's own meaning for it, and Chrome closes the dialog on a second
//   Esc regardless of what `cancel` does, so a refusal would be a promise
//   the page cannot keep.
//
// ## The confirm dialog
//
// Every "are you sure?" in the tree is asked in ONE page-built dialog,
// `components::confirm_dialog` (`#confirm-dialog`), which `ui::layout::page`
// renders once per document. Nothing asks through the browser's own confirm
// dialog: its OK / Cancel names no action, it cannot be styled as destructive, and it
// leaves focus wherever the browser likes. The dialog is a modal like any
// other, so everything above holds for it — Cancel has focus as it opens (a
// stray Enter cancels), Tab wraps inside it, Esc and the backdrop close it, and
// focus goes back to the control that asked. What it adds:
//
// - The action's own words. Its title and its confirm button both read the
//   action's label ("Revoke session", "Delete files"), never "OK".
// - The action's tone. The dialog renders two confirm buttons, a danger one
//   and a primary one, both hidden; the tone shows one of them. The rule:
//   `danger` when this app cannot undo the action — data is deleted, access
//   is taken from someone, a Stripe object is archived — and `primary` when
//   the app offers its undo (Disable has Enable, Archive product has Publish,
//   Reset to environment holds until the restart). The classes are the
//   markup's (`components::Action`), so no script writes a button class.
// - Focus after the action, not just after the dialog. A confirmed htmx
//   request often swaps out the very row its control sat in (a revoked
//   session, a deleted user), and focus would fall to <body>. Before the
//   request goes, the asking control's place is noted — its row, that row's
//   position in its list, the control's position among the row's tab stops —
//   and if the control is gone once the request has landed, focus goes to the
//   same control in the row now at that place (the replacement row, or the
//   one that moved up), else the nearest row after or before it that has a
//   control. When no row with a control is left — the last one was deleted,
//   and the answer put an empty state where the list was — focus goes to
//   that empty state's own action ("Add provider"), or to the empty state
//   itself, which says the list is empty; only with none of those does it go
//   to `main#content`. The empty state is looked for where the list was: in
//   the row's own card (found again by its place among the target's cards)
//   when the row sat in one, else anywhere in the request's target. A list
//   re-rendered whole by the response is found again inside the request's
//   target by its position there.
//
// Two ways in for a page, and no other (chrome itself also asks here before
// an htmx swap discards unsaved changes, see "Unsaved changes in the page"):
//   hx-confirm="<question>" on an htmx control, with
//     data-confirm-label="<label>" and data-confirm-tone="danger|primary"
//     beside it. htmx asks through its `htmx:confirm` event, which this answers
//     for every request that has a question; the request goes only once the
//     confirm button is pressed.
//   window.impresspressConfirm({question, label, tone[, opener]}), for a
//     block's own script: a promise of true (confirmed) or false (cancelled,
//     however). `opener` is where focus returns; it defaults to the focused
//     control, which a mouse click does not always leave on the button (Safari,
//     Firefox on macOS), so a caller passes the button it has.
//
// A script that re-renders its own list after the action gets the same
// placement as htmx's path, in two steps, because only it knows when its
// re-render is done:
//   var keep = window.impresspressKeepFocus(opener, scope[, rows]); // before
//   ... the action, and the script's own re-render of `scope` ...
//   keep.restore();                                                  // after
// `scope` is the element the script re-renders the list inside (it stays in
// the document), and `rows` a selector for the list's rows when they are not
// `tr`/`li`. With no row with a control left (the list is empty, or its
// rows stay without controls, as an archived preset's does), focus goes to an
// empty state in `scope`, else to `scope` itself: the list's place, whatever
// the script now shows in it. `restore` does nothing when the opener is still
// there or something else already has focus.
// A confirm without a question, a label or a tone of danger or primary is a
// TypeError, not a generic "OK".
//
// Two guards keep this the only way to ask. Both use
// `test_support::dom::browser_confirm_references`, which finds any reference
// to the browser's own confirm — a global's (`window`, `self`, `globalThis`,
// `top`, `parent`) `.confirm` or `["confirm"]`, called, aliased or not, and a
// call of the bare name:
// - `ui::components::modal::tests::no_shipped_script_refers_to_the_browser
//   _confirm` reads every script file under `crates/` and `packages/`;
// - `htmx_guard::every_page_confirms_through_the_one_shared_dialog` reads every
//   crawled page: its inline scripts, every `hx-confirm` (labelled and toned),
//   and every dialog (none but the shared one holds a danger confirm).
// The same two also hold the danger button to this dialog: outside it, a
// button drawn in danger carries its own `hx-confirm`
// (`dom::unconfirmed_danger_buttons`, on every crawled page), and no script
// draws one or builds a button class from a prefix in the ordinary ways
// (`dom::danger_class_references` lists what it reads, on every script file
// and inline script, which is why this comment never spells the class). A control whose script asks through `impresspressConfirm` is a
// secondary.
//
// ## The delegated-action rule
//
// Page markup carries no `on*=` attribute. A control declares WHAT it does with
// `data-action="<verb>"` plus whatever `data-*` operands the verb needs, and a
// delegated listener on `document` reads them back. The reason is written out at
// `blocks/admin/pages/network.rs`: maud escapes an attribute VALUE as HTML, but
// an `onclick` value is not HTML, it is JavaScript source, so a page that ever
// interpolates request-shaped text into one has a script-execution site with no
// escaping in the way. A `data-*` operand read with `getAttribute` is inert text
// whatever it holds. It also collapses the same few behaviours — open a modal,
// close a modal, reveal a password field — from a hundred hand-written copies
// down to one.
//
// `data-action` is one namespace shared by every script in the tree, so a verb
// is prefixed by whoever owns it. The verbs below are chrome's; a block's own
// script owns verbs named for that block's page and ignores the rest. A listener
// that does not recognise a verb MUST fall through silently — more than one
// delegated listener sees every click.
//
// Two known exceptions to the prefix rule, both pre-existing and both safe only
// because of where they sit. `blocks/files/assets/files-browser.js` owns the
// bare verbs share/copy/delete/revoke, but binds them with `addEventListener`
// on the elements it built itself rather than reading them back from a
// delegated listener, so nothing here or there can collide.
// `blocks/tickets/public.rs` puts `data-action="ticket_submit"` on a Cloudflare
// Turnstile widget — `data-action` is Turnstile's OWN attribute there, not a
// verb of ours; the page renders without the shell, so this file is not loaded
// on it. Give that page a shell and the two meanings meet.
//
// Chrome's verbs:
//   modal-open    + data-modal-target="<id>"   open that modal
//   modal-close   [+ data-modal-target="<id>"] close that modal, or the one
//                                              the control sits in
//   reveal-toggle + data-reveal-target="<id>"  swap a password field between
//                                              masked and plain and set the
//                                              button's aria-pressed to match
//                                              (components::reveal_toggle)
//   mirror-value  + data-mirror-target="<id>"  as this control is edited, copy
//                                              its value into that field — the
//                                              colour swatch and its hex box
//                                              each name the other
//   copy-text     + data-copy-source="<id>"    copy that element's text, or
//                                              that field's value, and flash
//                                              "Copied" on the button for 1.5s;
//                                              when it cannot be copied, show
//                                              it (impresspressCopy, below)
//   confirm-accept                             the shared confirm dialog's
//                                              confirm button: close it, and
//                                              answer what it asked with yes
//   drawer-open / drawer-close                 section 2 above
//
// Plus an attribute with no verb, because it describes the element rather
// than a control acting on it:
//   [data-submit-on-enter]               a textarea where Enter submits the
//                                        enclosing form and Shift+Enter keeps
//                                        inserting a newline (chat composers)
//
// And two events on `document.body`, for the htmx `HX-Trigger` headers
// (`ui::html_response_opening_modal`, `ui::html_response_closing_modal`) and
// for a block's script that fills a modal before showing it:
//   openModal  {id[, opener]}   open that modal; `opener` (an element, from a
//                               script) is where focus returns
//   closeModal {id}             close it
(function () {
    if (window.__modalInit) return;
    window.__modalInit = true;

    // The modals this section opened and that are still open, oldest first:
    // `{dialog, id, opener}`. The last one is the one Tab is kept inside.
    var open = [];
    // The toast container, held so it can be moved into and out of dialogs
    // (see the note at the head of this section).
    var toasts = document.getElementById("toast-container");
    // The element that issued the latest htmx request: a modal answered by a
    // request opens after it, by which time a click on a non-focusable card
    // has left nothing focused to return to.
    var lastRequester = null;

    function modalById(id) {
        var el = id ? document.getElementById(id) : null;
        return el && el.tagName === "DIALOG" ? el : null;
    }

    function entryFor(dialog) {
        for (var i = 0; i < open.length; i++) {
            if (open[i].dialog === dialog) return open[i];
        }
        return null;
    }

    function usable(el) {
        return !!el && el !== document.body && el.isConnected === true &&
            typeof el.focus === "function";
    }

    function openModal(id, opener) {
        var dialog = modalById(id);
        if (!dialog || dialog.open) return;
        settleClosed(dialog);
        var from = usable(opener) ? opener : document.activeElement;
        if (!usable(from)) from = lastRequester;
        from = usable(from) ? from : null;
        open.push({ dialog: dialog, id: id, opener: from, openerId: from && from.id ? from.id : "" });
        dialog.showModal();
        homeToasts();
    }

    function closeDialog(dialog) {
        if (!dialog || !dialog.open) return;
        dialog.close();
        homeToasts();
    }

    function closeModal(id) {
        closeDialog(modalById(id));
    }

    // Put the toast container in the topmost open modal, or back in <body>.
    //
    // Every toast is announced once, when it is added: an error as
    // `role="alert"`, the rest through the container's polite status region.
    // Moving the container must not announce them again. An element with
    // `role="alert"` is announced when it is INSERTED, and moving is removal
    // plus insertion, so the role comes off every toast already shown before
    // the move; a polite region is announced on what is added to it, not on
    // what it arrives with, so those need nothing.
    function homeToasts() {
        if (!toasts) return;
        var home = document.body;
        for (var i = open.length - 1; i >= 0; i--) {
            var d = open[i].dialog;
            if (d.open && d.isConnected === true) { home = d; break; }
        }
        if (toasts.parentNode === home) return;
        Array.prototype.forEach.call(toasts.querySelectorAll('[role="alert"]'), function (shown) {
            shown.removeAttribute("role");
        });
        home.appendChild(toasts);
    }

    // ## Esc on a form with unsaved changes
    //
    // The first Esc on a modal whose form has been changed is cancelled and
    // the modal says so ("Press Esc again to discard changes", announced
    // politely); the second Esc closes it. A keystroke is how a modal is most
    // easily closed by accident — mid-typing, aiming for something else — and
    // what it throws away is the operator's input. Close and Cancel stay
    // one-step: they are aimed at. Typing again after the warning withdraws
    // it, so the next Esc warns again rather than discarding what was just
    // typed. The browser may not let `cancel` be cancelled (without user
    // activation since the last one it closes anyway); then it closes, which
    // is the outcome the operator asked for twice.
    function formDirty(dialog) {
        var fields = dialog.querySelectorAll("input, select, textarea");
        for (var i = 0; i < fields.length; i++) {
            var f = fields[i];
            if (f.tagName === "SELECT") {
                var opts = f.options || [];
                for (var j = 0; j < opts.length; j++) {
                    if (opts[j].selected !== opts[j].defaultSelected) return true;
                }
                continue;
            }
            var type = f.type;
            if (type === "hidden" || type === "submit" || type === "button" || type === "reset") continue;
            if (type === "checkbox" || type === "radio") {
                if (f.checked !== f.defaultChecked) return true;
            } else if (f.value !== f.defaultValue) {
                return true;
            }
        }
        return false;
    }

    // ## Unsaved changes in the page
    //
    // An element with `data-unsaved-guard` holds fields a script saves (the
    // legal document editor). While one of them differs from its default value
    // (`formDirty`, the test the dialogs' Esc uses), the region's
    // `[data-unsaved-marker]` is shown, and leaving asks first:
    //
    // - a navigation that unloads the document (a link, the palette, reload,
    //   Back) through `beforeunload`, the one question the browser only lets
    //   itself ask;
    // - an htmx request that would swap the region out, which unloads nothing,
    //   in the confirm dialog (the `htmx:confirm` listener below).
    //
    // A script that has saved the fields says so with
    // `window.impresspressMarkSaved(region, [[field, value], …])`, naming the
    // value it SENT: that becomes the field's default, so what was typed while
    // the request was in flight is still unsaved.
    //
    // `leaving` holds the regions whose changes the reader has agreed to
    // discard, so a swap answered with a redirect does not ask twice. Typing
    // again, or a request that failed, withdraws it.
    var GUARDED = "[data-unsaved-guard]";
    var leaving = new WeakSet();

    function showUnsaved(region) {
        var marker = region.querySelector("[data-unsaved-marker]");
        if (!marker) return;
        if (formDirty(region)) marker.removeAttribute("hidden");
        else marker.setAttribute("hidden", "");
    }

    // The region inside `scope` (or `scope` itself) that would lose changes.
    function unsavedIn(scope) {
        var regions = document.querySelectorAll(GUARDED);
        for (var i = 0; i < regions.length; i++) {
            var r = regions[i];
            if (scope.contains(r) && !leaving.has(r) && formDirty(r)) return r;
        }
        return null;
    }

    window.impresspressMarkSaved = function (region, saved) {
        saved.forEach(function (pair) { pair[0].defaultValue = pair[1]; });
        showUnsaved(region);
    };

    document.addEventListener("input", function (e) {
        var region = e.target instanceof Element ? e.target.closest(GUARDED) : null;
        if (!region) return;
        leaving.delete(region);
        showUnsaved(region);
    });
    window.addEventListener("beforeunload", function (e) {
        if (!unsavedIn(document)) return;
        e.preventDefault();
        // What browsers that do not take `preventDefault` here read instead.
        e.returnValue = true;
    });
    // The browser puts typed text back into the fields when a page is returned
    // to, with no `input` event.
    window.addEventListener("pageshow", function () {
        Array.prototype.forEach.call(document.querySelectorAll(GUARDED), showUnsaved);
    });
    document.body.addEventListener("htmx:afterRequest", function (e) {
        if (e.detail && e.detail.successful === true) return;
        Array.prototype.forEach.call(document.querySelectorAll(GUARDED), function (region) {
            leaving.delete(region);
        });
    });

    var DISCARD_NOTE = "Press Esc again to discard changes";
    // The dialogs whose first Esc has been cancelled with the note showing.
    var warned = new WeakSet();
    function discardNote(dialog, show) {
        var note = dialog.querySelector(".modal__discard");
        if (!note) {
            if (!show) return;
            // Inserted empty and filled after: a status region announces what
            // is added to it.
            note = document.createElement("p");
            note.className = "modal__discard";
            note.setAttribute("role", "status");
            var footer = dialog.querySelector(".modal__footer");
            if (footer) footer.insertBefore(note, footer.firstChild);
            else (dialog.querySelector(".modal__body") || dialog).appendChild(note);
        }
        if (show) {
            setTimeout(function () {
                if (warned.has(dialog)) note.textContent = DISCARD_NOTE;
            }, 50);
        } else {
            note.textContent = "";
        }
        if (show) warned.add(dialog);
        else warned.delete(dialog);
    }

    // `cancel` does not bubble either.
    document.addEventListener("cancel", function (e) {
        var dialog = e.target;
        var entry = entryFor(dialog);
        if (!entry) return;
        if (!warned.has(dialog) && dialog.querySelector("form") && formDirty(dialog)) {
            e.preventDefault();
            discardNote(dialog, true);
        }
    }, true);
    document.addEventListener("input", function (e) {
        var t = e.target;
        if (!(t instanceof Element)) return;
        var dialog = t.closest("dialog");
        if (dialog && warned.has(dialog)) discardNote(dialog, false);
    });

    // The control that opens modal `id`, for when the one that did is gone.
    function triggerFor(id) {
        var all = document.querySelectorAll('[data-action="modal-open"][data-modal-target]');
        for (var i = 0; i < all.length; i++) {
            if (all[i].getAttribute("data-modal-target") === id) return all[i];
        }
        return null;
    }

    function focusOpenerOf(entry) {
        var candidates = [
            entry.opener,
            entry.openerId ? document.getElementById(entry.openerId) : null,
            triggerFor(entry.id),
            document.getElementById("content")
        ];
        for (var i = 0; i < candidates.length; i++) {
            var c = candidates[i];
            if (!usable(c)) continue;
            c.focus();
            if (document.activeElement === c) return;
        }
    }

    // `close` does not bubble, so it is caught on the way down. The browser
    // fires it from a queued task, so a `closeModal` trigger's `close` lands
    // after htmx has finished the swap that came in the same response — by
    // then a swapped-out opener has its replacement, which `focusOpenerOf`
    // finds.
    //
    // The confirm dialog's answer is given here too, last: by then focus is
    // back on the control that asked, so the action it starts starts there.
    function finishClose(entry, refocus) {
        open.splice(open.indexOf(entry), 1);
        discardNote(entry.dialog, false);
        homeToasts();
        // What it showed may be a secret shown once; it does not stay in the
        // page after the reader is done with it.
        if (entry.id === COPY_ID) document.getElementById(COPY_ID + "-text").defaultValue = "";
        if (refocus) focusOpenerOf(entry);
        if (asking && asking.dialog === entry.dialog) {
            var answered = asking;
            asking = null;
            answered.resolve(answered.accepted);
        }
    }
    document.addEventListener("close", function (e) {
        var entry = entryFor(e.target);
        // Open again: this is the late `close` of a closing already settled
        // when the dialog reopened (`settleClosed`), not of this opening.
        if (!entry || e.target.open) return;
        finishClose(entry, true);
    }, true);

    // A dialog that has closed but whose `close` event — a queued task — has
    // not landed yet is opened again: a quick reader asks twice, or presses
    // Esc and then the same control. Its last closing is finished now, so the
    // new opening starts clean and the late event finds nothing to undo. The
    // browser has already put focus back (`close()` does that itself), so
    // none is moved here.
    function settleClosed(dialog) {
        var stale = entryFor(dialog);
        if (stale && !dialog.open) finishClose(stale, false);
    }

    document.body.addEventListener("htmx:beforeRequest", function (e) {
        var elt = e.detail && e.detail.elt;
        if (elt instanceof Element) lastRequester = elt;
    });
    // An OPEN modal the swap took out of the document — a form whose target
    // holds the modal it sits in — closed with no `close` event at all, and
    // took focus with it: everything outside it was inert, so focus was in it.
    document.body.addEventListener("htmx:afterSwap", function () {
        var gone = null;
        for (var i = open.length - 1; i >= 0; i--) {
            if (open[i].dialog.isConnected !== true) gone = open.splice(i, 1)[0];
        }
        homeToasts();
        if (gone) focusOpenerOf(gone);
    });

    // The controls inside a dialog that Tab stops on, in document order.
    // Everything that CAN take focus, less what sequential navigation skips:
    // `tabindex="-1"`, disabled controls, hidden inputs, anything not
    // displayed, a `summary` that is not its `details`' own, and all but one
    // radio per group — the checked one, or the first when none is checked.
    var FOCUSABLE = 'a[href], area[href], button, input, select, textarea, summary, iframe, ' +
        '[tabindex], [contenteditable=""], [contenteditable="true"]';
    function tabStop(el, dialog) {
        if (el.getAttribute("tabindex") === "-1" || el.disabled === true) return false;
        if (el.getClientRects().length === 0) return false;
        if (el.tagName === "SUMMARY") {
            var details = el.parentNode;
            return !!details && details.tagName === "DETAILS" &&
                details.querySelector("summary") === el;
        }
        if (el.tagName !== "INPUT") return true;
        if (el.type === "hidden") return false;
        if (el.type !== "radio" || !el.name) return true;
        var group = Array.prototype.filter.call(
            dialog.querySelectorAll('input[type="radio"]'),
            function (r) { return r.name === el.name && r.disabled !== true; }
        );
        var checked = group.filter(function (r) { return r.checked === true; })[0];
        return el === (checked || group[0]);
    }
    function tabbable(dialog) {
        return Array.prototype.filter.call(dialog.querySelectorAll(FOCUSABLE), function (el) {
            return tabStop(el, dialog);
        });
    }

    // A toggle button: its name ("Show password") never changes, and
    // `aria-pressed` says whether the value is showing. The eye / eye-off icon
    // is CSS keyed off that same attribute, so it cannot disagree with it.
    function revealToggle(btn) {
        var input = document.getElementById(btn.getAttribute("data-reveal-target") || "");
        if (!input) return;
        var show = input.type === "password";
        input.type = show ? "text" : "password";
        btn.setAttribute("aria-pressed", show ? "true" : "false");
    }

    // `value` as the #rrggbb a colour input can hold, or null — the same rule
    // as `swatch_hex` in ui/settings_form.rs, which renders the first state.
    function hex6(value) {
        var m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(value.trim());
        if (!m) return null;
        var h = m[1].toLowerCase();
        if (h.length === 3) h = h[0] + h[0] + h[1] + h[1] + h[2] + h[2];
        return "#" + h;
    }

    // A colour swatch shows what its box means — the typed value, else the
    // default the box's placeholder names — and is marked `data-unset` (drawn
    // as "no colour", not the black a value-less colour input paints) when
    // that is not a hex colour. Picking on the swatch fills the box.
    function mirrorValue(el) {
        var target = document.getElementById(el.getAttribute("data-mirror-target") || "");
        if (!target) return;
        if (target.type === "color") {
            var hex = hex6(el.value) || (el.value.trim() === "" ? hex6(el.placeholder || "") : null);
            if (hex) {
                target.value = hex;
                target.removeAttribute("data-unset");
            } else {
                target.setAttribute("data-unset", "");
            }
        } else {
            target.value = el.value;
            if (el.type === "color") el.removeAttribute("data-unset");
        }
    }

    // window.impresspressCopy(text[, {opener, field}]): the one way a script
    // puts text on the clipboard. A promise of whether it got there.
    //
    // It may not: a browser gives a page no clipboard on a plain-http origin,
    // and can refuse one anywhere. The reader still gets the text, selected
    // and ready for the keyboard's own copy: in `field` when the page already
    // shows it in one, with a toast that says why it is selected; otherwise in
    // the shared copy dialog (`components::copy_dialog`), from which focus
    // returns to `opener`.
    var COPY_ID = "copy-dialog";
    function copy(text, options) {
        var o = options || {};
        return new Promise(function (resolve) {
            resolve(navigator.clipboard.writeText(text));
        }).then(function () { return true; }, function () {
            showToCopy(text, o);
            return false;
        });
    }
    window.impresspressCopy = copy;

    function showToCopy(text, o) {
        var field = o.field;
        if (field) {
            document.body.dispatchEvent(new CustomEvent("showToast", {
                detail: { message: "Couldn't copy it. Select it and copy it yourself.", type: "error" }
            }));
        } else {
            field = document.getElementById(COPY_ID + "-text");
            if (!field) throw new Error("this page has no #" + COPY_ID + " to show the text in");
            openModal(COPY_ID, o.opener instanceof Element ? o.opener : null);
            // After opening it: the dialog may have just closed with its
            // `close` event still queued, and `openModal` then finishes that
            // closing first, which clears this field (`finishClose`).
            // Its default, so Esc does not ask about unsaved changes.
            field.defaultValue = text;
        }
        field.focus();
        field.select();
    }

    // The text is read out of the DOM rather than carried in the operand: a
    // secret that is only shown once should not also be written into an
    // attribute, and reading `innerText` needs no escaping at all.
    function copyText(btn) {
        var src = document.getElementById(btn.getAttribute("data-copy-source") || "");
        if (!src) return;
        var field = src.tagName === "INPUT" || src.tagName === "TEXTAREA" ? src : null;
        var text = field ? field.value : src.innerText;
        if (!text) return;
        copy(text, { opener: btn, field: field }).then(function (copied) {
            if (!copied) return;
            var was = btn.textContent;
            btn.textContent = "Copied";
            setTimeout(function () { btn.textContent = was; }, 1500);
        });
    }

    // Backdrop dismissal. The backdrop is not an element: a click on it is a
    // click on the dialog itself at a point outside the dialog's box.
    var pressedOn = null;
    document.addEventListener("mousedown", function (e) { pressedOn = e.target; }, true);
    function onBackdrop(e, dialog) {
        if (pressedOn !== dialog) return false;
        var box = dialog.getBoundingClientRect();
        return e.clientX < box.left || e.clientX > box.right ||
            e.clientY < box.top || e.clientY > box.bottom;
    }

    document.addEventListener("click", function (e) {
        var t = e.target;
        if (!(t instanceof Element)) return;

        if (t.tagName === "DIALOG" && t.open && entryFor(t) && !t.querySelector("form") &&
            onBackdrop(e, t)) {
            closeDialog(t);
            return;
        }

        var el = t.closest("[data-action]");
        if (!el) return;
        var action = el.getAttribute("data-action");
        if (action === "modal-open") {
            openModal(el.getAttribute("data-modal-target") || "", el);
            e.preventDefault();
        } else if (action === "modal-close") {
            var target = el.getAttribute("data-modal-target");
            closeDialog(target === null ? el.closest("dialog") : modalById(target));
            e.preventDefault();
        } else if (action === "reveal-toggle") {
            revealToggle(el);
            e.preventDefault();
        } else if (action === "copy-text") {
            copyText(el);
            e.preventDefault();
        } else if (action === "confirm-accept") {
            if (asking && asking.dialog.contains(el)) {
                asking.accepted = true;
                closeDialog(asking.dialog);
            }
            e.preventDefault();
        }
    });

    document.addEventListener("input", function (e) {
        var el = e.target;
        if (!(el instanceof Element)) return;
        if (el.getAttribute("data-action") !== "mirror-value") return;
        mirrorValue(el);
    });

    document.addEventListener("keydown", function (e) {
        if (e.key === "Tab" && open.length) {
            var dialog = open[open.length - 1].dialog;
            var items = tabbable(dialog);
            if (!items.length) { e.preventDefault(); return; }
            var first = items[0];
            var last = items[items.length - 1];
            var active = document.activeElement;
            var inside = dialog.contains(active);
            if (e.shiftKey && (!inside || active === first || active === dialog)) {
                last.focus();
                e.preventDefault();
            } else if (!e.shiftKey && (!inside || active === last)) {
                first.focus();
                e.preventDefault();
            }
            return;
        }
        // Two chat composers had the same nine-word `onkeydown` attribute.
        if (e.key !== "Enter" || e.shiftKey) return;
        var box = e.target;
        if (!(box instanceof Element) || !box.hasAttribute("data-submit-on-enter")) return;
        var form = box.closest("form");
        if (!form) return;
        e.preventDefault();
        form.requestSubmit();
    });

    // The htmx response-header channel, both directions, and the door a
    // block's own script opens a modal through. A handler that answers with a
    // modal says so in `HX-Trigger-After-Swap` rather than appending a script
    // that opens it — four copies of that script existed, one of them built
    // by `format!` with a record id interpolated into JavaScript source.
    document.body.addEventListener("closeModal", function (e) {
        var d = e.detail || {};
        if (d.id) closeModal(d.id);
    });
    document.body.addEventListener("openModal", function (e) {
        var d = e.detail || {};
        if (d.id) openModal(d.id, d.opener instanceof Element ? d.opener : null);
    });

    // ## The confirm dialog (see the head of this section)

    var CONFIRM_ID = "confirm-dialog";
    // The question the confirm dialog is asking now: `{dialog, resolve,
    // accepted}`, answered from the dialog's `close` event.
    var asking = null;

    function askToConfirm(options) {
        var o = options || {};
        if (typeof o.question !== "string" || o.question === "" ||
            typeof o.label !== "string" || o.label === "" ||
            (o.tone !== "danger" && o.tone !== "primary")) {
            throw new TypeError(
                "a confirm needs a question, a label and a tone of danger or primary; got " +
                JSON.stringify({ question: o.question, label: o.label, tone: o.tone })
            );
        }
        var dialog = modalById(CONFIRM_ID);
        if (!dialog) throw new Error("this page has no #" + CONFIRM_ID + " to confirm in");
        // One question at a time. The page behind an open dialog is inert, so
        // a second can only come from a script, and it is not asked.
        if (dialog.open) return Promise.resolve(false);
        // The last question's answer, if its `close` has not landed yet.
        settleClosed(dialog);
        // Text, never markup: a question quotes names people chose.
        document.getElementById(CONFIRM_ID + "-title").textContent = o.label;
        document.getElementById(CONFIRM_ID + "-question").textContent = o.question;
        var buttons = dialog.querySelectorAll('[data-action="confirm-accept"]');
        for (var i = 0; i < buttons.length; i++) {
            var b = buttons[i];
            b.textContent = o.label;
            if (b.getAttribute("data-confirm-tone") === o.tone) b.removeAttribute("hidden");
            else b.setAttribute("hidden", "");
        }
        return new Promise(function (resolve) {
            asking = { dialog: dialog, resolve: resolve, accepted: false };
            openModal(CONFIRM_ID, o.opener instanceof Element ? o.opener : null);
        });
    }

    // The confirm half's one global: a block script's way in. A function
    // rather than an event, because the caller needs the answer back.
    window.impresspressConfirm = askToConfirm;

    // Where focus goes once a confirmed htmx request has landed, noted before
    // it goes (see the head of this section).
    var keeping = null;
    // What a selector for an empty state matches: the framed one and the
    // one-line note (`components::{empty_state, empty_note}`).
    var EMPTY = ".empty, .empty-note";

    // The lists with `tag`'s name in `scope`, `scope` itself first if it is
    // one, in document order — the same walk before and after a swap, so a
    // position in it names the same list in the re-rendered markup.
    function listsIn(scope, tag) {
        var found = scope.tagName === tag ? [scope] : [];
        return found.concat(Array.prototype.slice.call(scope.querySelectorAll(tag.toLowerCase())));
    }

    // `rows` is what a row is: a table's or a list's (`tr, li`) on htmx's
    // path; a script whose list is built of other elements names them.
    function noteFocusPlace(opener, target, rows) {
        var row = opener.closest(rows || "tr, li");
        var list = row ? row.parentNode : null;
        var scope = target instanceof Element ? target : null;
        var card = row ? row.closest(".card") : null;
        return {
            cardAt: card && scope && card !== scope && scope.contains(card) ?
                Array.prototype.indexOf.call(scope.querySelectorAll(".card"), card) : -1,
            opener: opener,
            list: list,
            rowAt: list ? Array.prototype.indexOf.call(list.children, row) : -1,
            controlAt: row ? tabbable(row).indexOf(opener) : -1,
            scope: scope,
            scopeId: scope ? scope.id : "",
            listAt: list && scope && scope.contains(list) ? listsIn(scope, list.tagName).indexOf(list) : -1
        };
    }

    function placeAfterSwap(k) {
        if (k.opener.id) {
            var same = document.getElementById(k.opener.id);
            if (usable(same)) return same;
        }
        var list = k.list && k.list.isConnected === true ? k.list : null;
        if (!list && k.listAt >= 0) {
            var scope = k.scope && k.scope.isConnected === true ? k.scope :
                (k.scopeId ? document.getElementById(k.scopeId) : null);
            if (scope) list = listsIn(scope, k.list.tagName)[k.listAt] || null;
        }
        if (!list || k.rowAt < 0) return emptyStatePlace(k);
        var rows = list.children;
        var order = [];
        for (var i = k.rowAt; i < rows.length; i++) order.push(rows[i]);
        for (var j = Math.min(k.rowAt, rows.length) - 1; j >= 0; j--) order.push(rows[j]);
        for (var n = 0; n < order.length; n++) {
            var items = tabbable(order[n]);
            if (items.length) return items[Math.min(Math.max(k.controlAt, 0), items.length - 1)];
        }
        return emptyStatePlace(k);
    }

    // No row with a control is left: the empty state the answer put in the
    // list's place, looked for in the row's own card or, when it sat in none,
    // in the request's target (an empty state elsewhere on the page says
    // nothing about this list). Its own action if it offers
    // one; else the empty state itself, made focusable from script only
    // (`tabindex="-1"`), so a screen reader reads that the list is empty.
    function emptyStatePlace(k) {
        var scope = k.scope && k.scope.isConnected === true ? k.scope :
            (k.scopeId ? document.getElementById(k.scopeId) : null);
        if (!scope) return null;
        // The row's own card, at its place among the target's cards, when
        // the row sat in one: another card's empty state is not this list's.
        var region = scope;
        if (k.cardAt >= 0) {
            region = scope.querySelectorAll(".card")[k.cardAt];
            if (!region) return null;
        }
        var empty = region.matches(EMPTY) ? region : region.querySelector(EMPTY);
        if (!empty || empty.getClientRects().length === 0) {
            // A script's list says it is empty in its own words, in the
            // element it names as the list's place: that element.
            return k.ownScope && scope.getClientRects().length > 0 ? focusableFromScript(scope) : null;
        }
        var actions = tabbable(empty);
        if (actions.length) return actions[0];
        return focusableFromScript(empty);
    }

    function focusableFromScript(el) {
        if (!el.hasAttribute("tabindex")) el.setAttribute("tabindex", "-1");
        return el;
    }

    // Focus is placed only when it was lost: a control still there keeps
    // it, and a response that moved it somewhere on purpose (a modal it
    // opened, a field it named) is left be.
    function placeFocus(k) {
        if (k.opener.isConnected === true || usable(document.activeElement)) return;
        var place = placeAfterSwap(k);
        if (place) {
            place.focus();
            return;
        }
        var content = document.getElementById("content");
        if (usable(content)) content.focus();
    }

    // The script path's two steps (see the head of this section).
    window.impresspressKeepFocus = function (opener, scope, rows) {
        if (!(opener instanceof Element)) throw new TypeError("impresspressKeepFocus needs the control that asked");
        if (!(scope instanceof Element)) throw new TypeError("impresspressKeepFocus needs the element the list is drawn in");
        var k = noteFocusPlace(opener, scope, rows);
        k.ownScope = true;
        return { restore: function () { placeFocus(k); } };
    };

    // htmx fires this before every request. Two questions can hold one back:
    // the element's own (`hx-confirm` on it or an ancestor; the label and tone
    // are read off the element that carries it), then whether to discard the
    // unsaved changes its swap would take out of the page (see "Unsaved
    // changes in the page").
    document.body.addEventListener("htmx:confirm", function (e) {
        var d = e.detail || {};
        var region = d.target instanceof Element ? unsavedIn(d.target) : null;
        if (!d.question && !region) return;
        e.preventDefault();
        var elt = d.elt instanceof Element ? d.elt : null;
        var asker = elt ? elt.closest("[hx-confirm]") || elt : null;
        var asked = d.question ? askToConfirm({
            question: d.question,
            label: asker ? asker.getAttribute("data-confirm-label") : null,
            tone: asker ? asker.getAttribute("data-confirm-tone") : null,
            opener: elt
        }) : Promise.resolve(true);
        asked.then(function (yes) {
            if (!yes || !region) return yes;
            return askToConfirm({
                question: "You have unsaved changes. Leaving this page discards them.",
                label: "Discard changes",
                tone: "danger",
                opener: elt
            }).then(function (discard) {
                if (discard) leaving.add(region);
                return discard;
            });
        }).then(function (yes) {
            if (!yes) return;
            if (elt && d.question) keeping = noteFocusPlace(elt, d.target);
            d.issueRequest(true);
        });
    });

    // htmx fires `htmx:afterRequest` on the issuing element, and, when the
    // swap took that element out, again on its nearest ancestor still in the
    // document, so it reaches <body> either way. The second time `detail.elt`
    // is that ancestor (htmx sets it to whatever the event fires on), so the
    // request is recognised by `detail.requestConfig.elt`, the element that
    // issued it. That field is not one htmx documents: it is there because
    // htmx dispatches `htmx:configRequest` with the request config AS its
    // detail, and every dispatch stamps `detail.elt` (htmx 2.0.4, and 1.9 the
    // same way). Check it again on an htmx upgrade; `chrome_dom.mjs` models
    // it.
    document.body.addEventListener("htmx:afterRequest", function (e) {
        var k = keeping;
        var cfg = e.detail && e.detail.requestConfig;
        if (!k || !cfg || cfg.elt !== k.opener) return;
        keeping = null;
        placeFocus(k);
    });
})();

// --- 5. after-success effects of htmx requests ---
//
// What a control does once ITS OWN htmx request succeeds, declared as
// attributes on the element that issued the request (the form, or the button
// carrying `hx-post`/`hx-delete`):
//
//   data-reload-on-success          reload the page — for an `hx-swap="none"`
//                                   action whose result only a fresh render
//                                   shows (a created row, a restored product)
//   data-reset-on-success           reset the form, so the next entry starts
//                                   empty
//   data-remove-on-success="<id>"   remove that element — an empty-state line
//                                   the swap has just contradicted
//   data-scroll-on-success="<id>"   scroll that element to its bottom — the
//                                   list the swap has just appended to
//
// These are not `hx-on--after-request` attributes because htmx compiles an
// `hx-on` value with `new Function`, which a content-security policy treats as
// eval, and the policy every page is served with has no `'unsafe-eval'`:
// `wafer-run/security-headers` refuses to add it. An `hx-on` handler therefore
// never runs — the browser logs a CSP refusal and the page does nothing.
// `ui::layout::page` sets htmx's `allowEval` to false as well, so htmx itself
// refuses every eval-shaped attribute (`hx-on`, a `js:` value, a trigger
// filter) with an `htmx:evalDisallowedError` rather than leaving it to the
// policy, and `ui::tests::pages_carry_no_htmx_eval_attributes` keeps them out
// of the markup.
//
// Only the issuing element's own attributes count, read from
// `detail.elt`. A failed request does none of this; section 3 above toasts it.
(function () {
    if (window.__successEffectsInit) return;
    window.__successEffectsInit = true;

    document.body.addEventListener("htmx:afterRequest", function (e) {
        var detail = e.detail || {};
        if (detail.successful !== true) return;
        var el = detail.elt;
        if (!(el instanceof Element)) return;

        var removeId = el.getAttribute("data-remove-on-success");
        if (removeId) {
            var gone = document.getElementById(removeId);
            if (gone) gone.remove();
        }
        if (el.hasAttribute("data-reset-on-success") && typeof el.reset === "function") {
            el.reset();
        }
        var scrollId = el.getAttribute("data-scroll-on-success");
        if (scrollId) {
            var list = document.getElementById(scrollId);
            if (list) list.scrollTop = list.scrollHeight;
        }
        if (el.hasAttribute("data-reload-on-success")) {
            window.location.reload();
        }
    });
})();

// --- 6. list search ---
// A list's search box (`ui::components::SearchInput`, marked
// `data-search-input`) searches as the operator types and its response
// re-renders the page body, the box included.
//
// Which element made the request is `detail.requestConfig.elt`, which htmx
// documents for both events below. `detail.elt` is NOT it here: htmx fires
// `htmx:beforeSwap` and `htmx:afterSwap` on the swap target, and `elt` is the
// element an event fires on — `main#content`.
//
// Stale responses. When the operator types on while a request is in flight,
// that response is for a term the box no longer holds: swapping it in would
// put the shorter term back in the box (eating what was typed since) and put
// a URL the operator has already moved past in the address bar. So it is
// dropped — no swap, no URL change — and the box's own pending trigger
// searches the term it holds now. A response whose box is no longer on the
// page (a later response already replaced it) is dropped for the same reason.
document.body.addEventListener("htmx:beforeSwap", function (e) {
    var d = e.detail || {};
    var cfg = d.requestConfig;
    var box = cfg && cfg.elt;
    if (!(box instanceof Element) || !box.hasAttribute("data-search-input")) return;
    var sent = cfg.formData ? cfg.formData.get(box.getAttribute("name")) : null;
    if (!box.isConnected || box.value !== sent) d.shouldSwap = false;
});

// Once a search's list is on screen — from the box, or from its Clear link,
// which names the box in `data-search-clear` — the new box's
// `data-search-status` ("12 results for “ali”") goes into the page's
// `#search-status` live region, outside the swapped body, so a screen reader
// hears what the search found. After Clear, focus goes back to the box: the
// link that had it is gone, and the box is where the operator works next.
document.body.addEventListener("htmx:afterSwap", function (e) {
    var d = e.detail || {};
    var from = d.requestConfig && d.requestConfig.elt;
    if (!(from instanceof Element)) return;
    var cleared = from.hasAttribute("data-search-clear");
    if (!cleared && !from.hasAttribute("data-search-input")) return;
    var box = document.getElementById(
        cleared ? from.getAttribute("data-search-clear") : from.getAttribute("id")
    );
    if (!box) return;
    var status = document.getElementById("search-status");
    if (status) status.textContent = box.getAttribute("data-search-status") || "";
    if (cleared && typeof box.focus === "function") box.focus();
});
