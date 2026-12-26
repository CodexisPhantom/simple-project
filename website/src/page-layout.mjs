// The title is printed by the page, so the first heading of the text goes. On a page of the script API every
// function becomes two columns: what it takes and gives beside its signature and examples.

const element = (name, attributes, children = []) => ({
  type: 'paragraph',
  data: {hName: name, hProperties: attributes},
  children,
});
const text = (value) => ({type: 'text', value});
const code = (value) => ({type: 'inlineCode', value});
const plain = (node) => node.value ?? node.children?.map(plain).join('') ?? '';

const SIDE = /^Side: (.+)\.$/;
const CAPABILITY = /^Capability: (.+)\.$/;

/** `Name(a: A, b: B?): R` as its parameters and what it returns. */
export function signature(line) {
  const open = line.indexOf('(');
  if (open < 0) return;
  const parameters = [];
  let depth = 0;
  let start = open + 1;
  for (let at = open; at < line.length; at++) {
    const char = line[at];
    if ('({[<'.includes(char)) depth++;
    else if (')}]>'.includes(char) && line[at - 1] !== '-') depth--;
    if ((char === ',' && depth === 1) || depth === 0) {
      const part = line.slice(start, at).trim();
      if (part) {
        const colon = part.indexOf(':');
        parameters.push({name: part.slice(0, colon).trim(), type: part.slice(colon + 1).trim()});
      }
      start = at + 1;
    }
    if (depth === 0) {
      return {parameters, returns: line.slice(at + 1).replace(/^\s*:\s*/, '')};
    }
  }
}

function about(nodes, side) {
  const description = [];
  let capability;
  for (const node of nodes) {
    const line = node.type === 'paragraph' ? plain(node) : '';
    if (SIDE.test(line)) side = line.match(SIDE)[1];
    else if (CAPABILITY.test(line)) capability = line.match(CAPABILITY)[1];
    else if (node.type !== 'code') description.push(node);
  }
  return {description, capability, side};
}

function reference(name, nodes, pageSide) {
  const {description, capability, side} = about(nodes, pageSide);
  const blocks = nodes.filter((it) => it.type === 'code');
  const parsed = blocks[0] && signature(blocks[0].value);
  const facts = [];
  if (side) facts.push(element('p', {className: ['fn-side']}, [text(side[0].toUpperCase() + side.slice(1))]));
  if (capability) facts.push(element('p', {className: ['fn-needs']}, [text('Needs the capability '), code(capability)]));
  const parts = [element('div', {className: ['fn-facts']}, facts), ...description];
  if (parsed) {
    const rows = parsed.parameters.map(({name, type}) =>
      element('div', {}, [element('dt', {}, [code(name)]), element('dd', {}, [code(type)])]),
    );
    parts.push(element('p', {className: ['fn-label']}, [text('Parameters')]));
    parts.push(rows.length ? element('dl', {}, rows) : element('p', {}, [text('None.')]));
    parts.push(element('p', {className: ['fn-label']}, [text('Returns')]));
    parts.push(element('p', {}, [parsed.returns === '()' ? text('Nothing.') : code(parsed.returns)]));
  }
  return element('section', {className: ['fn']}, [
    name,
    element('div', {className: ['fn-text']}, parts),
    element('div', {className: ['fn-code']}, blocks),
  ]);
}

export default function pageLayout() {
  return (tree, file) => {
    const first = tree.children.findIndex((it) => it.type === 'heading' && it.depth === 1);
    if (first >= 0) tree.children.splice(first, 1);
    // A table wider than a phone scrolls, so the keyboard has to reach it.
    for (const node of tree.children) {
      if (node.type === 'table') node.data = {hProperties: {tabindex: 0}};
    }
    if (!/[\\/]docs[\\/]api[\\/](?!README)/.test(file.path)) return;

    const starts = tree.children.flatMap((it, at) => (it.type === 'heading' && it.depth === 2 ? [at] : []));
    if (!starts.length) return;
    const intro = tree.children.slice(0, starts[0]);
    const {side} = about(intro);
    const sections = starts.map((at, index) =>
      reference(tree.children[at], tree.children.slice(at + 1, starts[index + 1]), side),
    );
    // Each function says its side itself.
    tree.children = [...intro.filter((it) => !SIDE.test(it.type === 'paragraph' ? plain(it) : '')), ...sections];
  };
}
