// The host page: one frame for the page of each resource. Only the helper calls this.
'use strict';

// Each frame, with what waits until it has loaded.
const pages = new Map();
// As many as `sixm-ui` holds for a page that is not there yet.
const MOST_HELD = 64;

// To the origin of the page only: a frame that navigated away gets nothing.
const post = (frame, envelope) =>
  frame.contentWindow?.postMessage(JSON.parse(envelope), new URL(frame.src).origin);

window.sixm = {
  create(page, url) {
    const frame = document.createElement('iframe');
    const it = { frame, held: [] };
    // No way to the top of the browser, which every page shares, and no windows or downloads.
    frame.sandbox = 'allow-scripts allow-same-origin allow-forms';
    // Nothing is seen or takes input before the client says so.
    frame.style.visibility = 'hidden';
    frame.inert = true;
    frame.src = url;
    frame.onload = () => {
      const held = it.held;
      it.held = null;
      held?.forEach(envelope => post(frame, envelope));
    };
    pages.set(page, it);
    document.body.appendChild(frame);
  },
  show(page, visible, x, y, width, height, z) {
    const style = pages.get(page)?.frame.style;
    if (!style) return;
    Object.assign(style, {
      visibility: visible ? 'visible' : 'hidden',
      left: x + 'px',
      top: y + 'px',
      width: width + 'px',
      height: height + 'px',
      zIndex: z,
    });
  },
  // Every other frame is inert: it gets no input and cannot take the focus.
  focus(page) {
    for (const [number, it] of pages) it.frame.inert = number !== page;
    const it = pages.get(page);
    if (it) it.frame.focus();
    else document.activeElement?.blur();
  },
  destroy(page) {
    pages.get(page)?.frame.remove();
    pages.delete(page);
  },
  // Says when what was changed before has been drawn: two frames on.
  settled(count) {
    requestAnimationFrame(() => requestAnimationFrame(() => console.log('sixm:settled ' + count)));
  },
  send(page, envelope) {
    const it = pages.get(page);
    if (!it) return;
    if (!it.held) post(it.frame, envelope);
    else if (it.held.length < MOST_HELD) it.held.push(envelope);
  },
};
