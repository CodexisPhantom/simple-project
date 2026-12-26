import assert from 'node:assert/strict';
import test from 'node:test';
import githubMarkdown from './github-markdown.mjs';

const paragraph = (...children) => ({type: 'paragraph', children});
const text = (value) => ({type: 'text', value});
const bold = (value) => paragraph({type: 'strong', children: [text(value)]});
const code = (value) => ({type: 'code', value});
const run = (...children) => {
  const tree = {type: 'root', children};
  githubMarkdown()(tree);
  return tree.children;
};

test('an alert of GitHub becomes a box, without its marker', () => {
  const [box] = run({type: 'blockquote', children: [paragraph(text('[!WARNING]\nCare.'))]});
  assert.equal(box.name, 'admonition');
  assert.equal(box.attributes[0].value, 'warning');
  assert.equal(box.children[0].children[0].value, 'Care.');
});

test('an alert whose first line is bold keeps the bold text', () => {
  const bolded = {type: 'strong', children: [text('Not tried in the game.')]};
  const [box] = run({type: 'blockquote', children: [paragraph(text('[!NOTE]\n'), bolded)]});
  assert.deepEqual(box.children[0].children, [bolded]);
});

test('a quote without a marker stays a quote', () => {
  const [quote] = run({type: 'blockquote', children: [paragraph(text('As said.'))]});
  assert.equal(quote.type, 'blockquote');
});

test('two systems in a row become tabs', () => {
  const nodes = run(bold('Linux'), code('a'), bold('Windows'), code('b'), paragraph(text('after')));
  assert.equal(nodes.length, 2);
  assert.equal(nodes[0].name, 'Tabs');
  assert.deepEqual(nodes[0].children.map((it) => it.attributes[0].value), ['linux', 'windows']);
});

test('one system alone stays as it is', () => {
  assert.equal(run(bold('Linux'), code('a')).length, 2);
});
