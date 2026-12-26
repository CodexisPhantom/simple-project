import assert from 'node:assert/strict';
import test from 'node:test';
import pageLayout, {signature} from './page-layout.mjs';
import {interfaceTitle, route, title} from './pages.mjs';

test('a signature gives its parameters and what it returns', () => {
  assert.deepEqual(signature('Set(key: BagKey, of: (a: number, b: number) -> (), n: number?): { string }'), {
    parameters: [
      {name: 'key', type: 'BagKey'},
      {name: 'of', type: '(a: number, b: number) -> ()'},
      {name: 'n', type: 'number?'},
    ],
    returns: '{ string }',
  });
  assert.deepEqual(signature('Now(): ()'), {parameters: [], returns: '()'});
});

test('a function of the API becomes a section with the side of its page', () => {
  const paragraph = (value) => ({type: 'paragraph', children: [{type: 'text', value}]});
  const heading = (depth, value) => ({type: 'heading', depth, children: [{type: 'text', value}]});
  const tree = {
    type: 'root',
    children: [
      heading(1, 'log'),
      paragraph('Side: server.'),
      heading(2, 'Log'),
      {type: 'code', value: 'Log(text: string): ()'},
      paragraph('Writes a line.'),
    ],
  };
  pageLayout()(tree, {path: '/r/docs/api/log.md'});
  assert.equal(tree.children.length, 1);
  const [name, words, blocks] = tree.children[0].children;
  assert.equal(name.type, 'heading');
  assert.equal(words.children[0].children[0].children[0].value, 'Server');
  assert.equal(blocks.children[0].type, 'code');
});

test('the title of a page is its first heading outside code, and README is its folder', () => {
  assert.equal(title('<!-- made -->\n\n```cfg\n# no\n```\n\n# The `sixm` [programs](x.md)\n', 'f'), 'The sixm programs');
  assert.throws(() => title('text', 'f'), /starts with its title/);
  assert.equal(route('guide/about/README.md'), 'guide/about');
  assert.equal(route('guide/server/network.md'), 'guide/server/network');
});

test('an interface of the script API has a title to read', () => {
  assert.equal(interfaceTitle('server-entities'), 'Server entities');
  assert.equal(interfaceTitle('kvp'), 'KVP');
});
