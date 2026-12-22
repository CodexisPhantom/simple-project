const messages = document.getElementById("messages");
const form = document.getElementById("new");

window.addEventListener("message", (event) => {
  // Only the game may talk to this page.
  if (event.origin !== "https://app.sixm") return;
  const { from, text } = event.data.payload;
  const line = document.createElement("li");
  // Text of other players: never as HTML.
  line.textContent = `${from}: ${text}`;
  messages.append(line);
});

form.addEventListener("submit", (event) => {
  event.preventDefault();
  const message = { to: Number(form.elements.to.value), text: form.elements.text.value };
  fetch("https://phone.sixm/__callback/send", { method: "POST", body: JSON.stringify(message) });
});
