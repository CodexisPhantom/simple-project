// @ts-check
/// <reference path="../types/ui/$NAME.d.ts" />

const title = /** @type {HTMLElement} */ (document.getElementById("title"));
const count = /** @type {HTMLElement} */ (document.getElementById("count"));
const closing = /** @type {HTMLElement} */ (document.getElementById("close"));
let presses = 0;

window.addEventListener("message", (event) => {
  // Only the game may talk to this page.
  if (event.origin !== "https://app.sixm") return;
  /** @type {SixmMessage} */
  const message = event.data;
  title.textContent = message.payload.title;
});

count.addEventListener("click", () => {
  presses += 1;
  count.textContent = String(presses);
});

closing.addEventListener("click", () => {
  /** @type {SixmCallbacks["close"]["request"]} */
  const request = { presses };
  fetch("https://$NAME.sixm/__callback/close", { method: "POST", body: JSON.stringify(request) });
});
