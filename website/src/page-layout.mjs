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

/** A type as code, with a link from each name that the API's page of types explains. */
function typed(type, {base, types}) {
  const parts = type.split(/(\w+)/).filter(Boolean);
  return element(
    'code',
    {},
    parts.map((part) =>
      types.includes(part) ? element('a', {href: `${base}api/#${part.toLowerCase()}`}, [text(part)]) : text(part),
    ),
  );
}

/** The one block of all types becomes a heading and a block for each, so that each has an address. */
function eachType(tree) {
  // The generator leaves the column of descriptions without a name, which a screen reader reads as nothing.
  const empty = tree.children.find((it) => it.type === 'table')?.children[0].children.find((it) => !plain(it));
  if (empty) empty.children = [text('What it is')];
  const at = tree.children.findIndex((it) => it.type === 'heading' && plain(it) === 'Types');
  const block = tree.children[at + 1];
  if (at < 0 || block?.type !== 'code') return;
  const types = block.value.split(/(?<=^export type .*$)\n/m).flatMap((value) => {
    const name = value.match(/^export type (\w+)/m)[1];
    return [{type: 'heading', depth: 3, children: [text(name)]}, {type: 'code', lang: block.lang, value}];
  });
  tree.children.splice(at + 1, 1, ...types);
}

/** "## 2. Start it": the number stands on a marker of its own. */
function markSteps(tree) {
  for (const node of tree.children) {
    const first = node.type === 'heading' && node.depth === 2 && node.children[0];
    const step = first?.type === 'text' && first.value.match(/^(\d+)\. /);
    if (!step) continue;
    first.value = ` ${first.value.slice(step[0].length)}`;
    node.children.unshift(element('span', {className: ['step']}, [text(step[1])]));
  }
}

function reference(name, nodes, pageSide, links) {
  const {description, capability, side} = about(nodes, pageSide);
  const blocks = nodes.filter((it) => it.type === 'code');
  const parsed = blocks[0] && signature(blocks[0].value);
  const facts = [];
  if (side) facts.push(element('p', {className: ['fn-side']}, [text(side[0].toUpperCase() + side.slice(1))]));
  if (capability) facts.push(element('p', {className: ['fn-needs']}, [text('Needs the capability '), code(capability)]));
  const parts = [element('div', {className: ['fn-facts']}, facts), ...description];
  if (parsed) {
    const rows = parsed.parameters.map(({name, type}) =>
      element('div', {}, [element('dt', {}, [code(name)]), element('dd', {}, [typed(type, links)])]),
    );
    parts.push(element('p', {className: ['fn-label']}, [text('Parameters')]));
    parts.push(rows.length ? element('dl', {}, rows) : element('p', {}, [text('None.')]));
    parts.push(element('p', {className: ['fn-label']}, [text('Returns')]));
    parts.push(element('p', {}, [parsed.returns === '()' ? text('Nothing.') : typed(parsed.returns, links)]));
  }
  return element('section', {className: ['fn']}, [
    name,
    element('div', {className: ['fn-text']}, parts),
    element('div', {className: ['fn-code']}, blocks),
  ]);
}

export default function pageLayout({base = '/', types = []} = {}) {
  return (tree, file) => {
    const first = tree.children.findIndex((it) => it.type === 'heading' && it.depth === 1);
    if (first >= 0) tree.children.splice(first, 1);
    // A table wider than a phone scrolls, so the keyboard has to reach it.
    for (const node of tree.children) {
      if (node.type === 'table') node.data = {hProperties: {tabindex: 0}};
    }
    markSteps(tree);
    if (/[\\/]docs[\\/]api[\\/]README\.md$/.test(file.path)) return eachType(tree);
    if (!/[\\/]docs[\\/]api[\\/]/.test(file.path)) return;

    const starts = tree.children.flatMap((it, at) => (it.type === 'heading' && it.depth === 2 ? [at] : []));
    if (!starts.length) return;
    const intro = tree.children.slice(0, starts[0]);
    const {side} = about(intro);
    const sections = starts.map((at, index) =>
      reference(tree.children[at], tree.children.slice(at + 1, starts[index + 1]), side, {base, types}),
    );
    // Each function says its side itself.
    tree.children = [...intro.filter((it) => !SIDE.test(it.type === 'paragraph' ? plain(it) : '')), ...sections];
  };
}
