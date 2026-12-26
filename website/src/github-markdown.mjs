// Two things the pages write in plain Markdown, so that they read well on GitHub, and the site shows better:
//
//   > [!WARNING]            a note, warning or caution of GitHub becomes the box of the site
//
//   **Linux**               a name of a system, a block of code, and the same for another system
//   (block of code)         become tabs. The reader chooses once, for every page.
//   **Windows**
//   (block of code)

// GitHub's names to Docusaurus's. Colour has one meaning each, as in the launcher: amber warns, red stops.
const ALERTS = {
  NOTE: {type: 'note', title: 'Note'},
  TIP: {type: 'tip', title: 'Tip'},
  WARNING: {type: 'warning', title: 'Warning'},
  CAUTION: {type: 'danger', title: 'Caution'},
};
const SYSTEMS = ['Linux', 'Windows'];

const element = (name, attributes, children) => ({
  type: 'mdxJsxFlowElement',
  name,
  attributes: Object.entries(attributes).map(([key, value]) => ({type: 'mdxJsxAttribute', name: key, value})),
  children,
});

export default function githubMarkdown() {
  return (tree) => visit(tree);
}

function visit(node) {
  if (!node.children) return;
  node.children.forEach(visit);
  node.children = tabs(node.children.map(alert));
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
  return element('admonition', ALERTS[match[1]], children);
}

/** The system a paragraph names and nothing else. */
function system(node) {
  const [only, ...more] = node?.type === 'paragraph' ? node.children : [];
  const [text] = only?.type === 'strong' && !more.length ? only.children : [];
  return SYSTEMS.includes(text?.value) ? text.value : undefined;
}

function tabs(nodes) {
  const result = [];
  for (let at = 0; at < nodes.length; ) {
    const items = [];
    for (let next = at; system(nodes[next]) && nodes[next + 1]?.type === 'code'; next += 2) {
      const label = system(nodes[next]);
      items.push(element('TabItem', {value: label.toLowerCase(), label}, [nodes[next + 1]]));
    }
    if (items.length > 1) {
      result.push(element('Tabs', {groupId: 'system'}, items));
      at += items.length * 2;
    } else {
      result.push(nodes[at]);
      at += 1;
    }
  }
  return result;
}
