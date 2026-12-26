// Two things the pages write in plain Markdown, so that they read well on GitHub, and the site shows better:
//
//   > [!WARNING]            a note, tip, warning or caution of GitHub becomes a box
//
//   **Linux**               a name of a system, a block of code, and the same for another system
//   (block of code)         become tabs. The reader chooses once, for every page.
//   **Windows**
//   (block of code)

// GitHub's names to Starlight's boxes. Colour has one meaning each, as in the launcher: amber warns, red stops.
const ALERTS = {
  NOTE: {type: 'note', title: 'Note'},
  TIP: {type: 'tip', title: 'Tip'},
  WARNING: {type: 'caution', title: 'Warning'},
  CAUTION: {type: 'danger', title: 'Caution'},
};
const SYSTEMS = ['Linux', 'Windows'];

/** A node that becomes the element `name` with these attributes. */
const element = (name, attributes, children = []) => ({
  type: 'paragraph',
  data: {hName: name, hProperties: attributes},
  children,
});

export default function githubMarkdown() {
  return (tree) => {
    let groups = 0;
    const visit = (node) => {
      if (!node.children) return;
      node.children.forEach(visit);
      node.children = tabs(node.children.map(alert), () => ++groups);
    };
    visit(tree);
  };
}

function alert(node) {
  if (node.type !== 'blockquote') return node;
  const first = node.children[0];
  const text = first?.type === 'paragraph' && first.children[0];
  const match = text && text.type === 'text' && /^\[!(\w+)\][ \t]*(\n|$)/.exec(text.value);
  if (!match || !ALERTS[match[1]]) return node;
  text.value = text.value.slice(match[0].length);
  const rest = first.children.filter((it) => it.value !== '');
  const children = rest.length ? node.children : node.children.slice(1);
  if (rest.length) first.children = rest;
  const {type, title} = ALERTS[match[1]];
  return element('aside', {'aria-label': title, className: ['starlight-aside', `starlight-aside--${type}`]}, [
    element('p', {className: ['starlight-aside__title'], 'aria-hidden': 'true'}, [{type: 'text', value: title}]),
    element('div', {className: ['starlight-aside__content']}, children),
  ]);
}

/** The system a paragraph names and nothing else. */
function system(node) {
  const [only, ...more] = node?.type === 'paragraph' ? node.children : [];
  const [text] = only?.type === 'strong' && !more.length ? only.children : [];
  return SYSTEMS.includes(text?.value) ? text.value : undefined;
}

// Radio buttons and a style sheet, so that the tabs work without scripts and with the keyboard.
function tabs(nodes, group) {
  const result = [];
  for (let at = 0; at < nodes.length; ) {
    const items = [];
    for (let next = at; system(nodes[next]) && nodes[next + 1]?.type === 'code'; next += 2) {
      items.push({label: system(nodes[next]), code: nodes[next + 1]});
    }
    if (items.length < 2) {
      result.push(nodes[at]);
      at += 1;
      continue;
    }
    const name = `system-${group()}`;
    const choices = items.map(({label}, index) =>
      element('label', {}, [
        element('input', {type: 'radio', name, value: label.toLowerCase(), checked: index === 0}),
        {type: 'text', value: label},
      ]),
    );
    result.push(
      element('div', {className: ['systems']}, [
        element('fieldset', {}, [element('legend', {className: ['sr-only']}, [{type: 'text', value: 'System'}]), ...choices]),
        ...items.map(({label, code}) => element('div', {'data-system': label.toLowerCase()}, [code])),
      ]),
    );
    at += items.length * 2;
  }
  return result;
}
