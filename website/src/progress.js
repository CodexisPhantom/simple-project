// Which lessons are done, kept in this browser only. Without it the course is the same list of links.
const KEY = 'sixm-lessons';

const done = () => {
  try {
    return new Set(JSON.parse(localStorage.getItem(KEY)) ?? []);
  } catch {
    return new Set();
  }
};

function show() {
  const finished = done();
  const lessons = [...document.querySelectorAll('.course [data-lesson]')];
  for (const lesson of lessons) {
    const is = finished.has(lesson.dataset.lesson);
    lesson.classList.toggle('done', is);
    lesson.querySelector('[data-done]').hidden = !is;
  }
  const progress = document.querySelector('.course [data-progress]');
  if (progress) {
    const count = lessons.filter((it) => finished.has(it.dataset.lesson)).length;
    progress.textContent = `${count} of ${lessons.length} lessons done`;
    progress.hidden = false;
  }
  for (const button of document.querySelectorAll('button[data-mark]')) {
    const is = finished.has(button.dataset.mark);
    button.textContent = is ? 'Done. Mark as not done' : 'Mark this lesson as done';
    button.hidden = false;
  }
}

for (const button of document.querySelectorAll('button[data-mark]')) {
  button.addEventListener('click', () => {
    const finished = done();
    if (!finished.delete(button.dataset.mark)) finished.add(button.dataset.mark);
    try {
      localStorage.setItem(KEY, JSON.stringify([...finished]));
    } catch {
      // A browser that keeps nothing still shows the course.
    }
    show();
  });
}
show();
