// The system chosen in one place is chosen everywhere, and on the next visit.
const KEY = 'sixm-system';
const inputs = [...document.querySelectorAll('.systems input[type="radio"]')];
const choose = (system) => {
  for (const input of inputs) if (input.value === system) input.checked = true;
};

if (inputs.length) {
  let saved;
  try {
    saved = localStorage.getItem(KEY);
  } catch {
    // A browser that keeps nothing starts with the first system.
  }
  if (inputs.some((input) => input.value === saved)) choose(saved);
  for (const input of inputs) {
    input.addEventListener('change', () => {
      choose(input.value);
      try {
        localStorage.setItem(KEY, input.value);
      } catch {
        // Chosen for this page only.
      }
    });
  }
}
