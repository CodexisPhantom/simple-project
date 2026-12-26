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
  assert.equal(title('<!-- made -->\n\n```toml\n# no\n```\n\n# The `sixm` [programs](x.md)\n', 'f'), 'The sixm programs');
  assert.throws(() => title('text', 'f'), /starts with its title/);
  assert.equal(route('guide/about/README.md'), 'guide/about');
  assert.equal(route('guide/server/network.md'), 'guide/server/network');
});

test('an interface of the script API has a title to read', () => {
  assert.equal(interfaceTitle('server-entities'), 'Server entities');
  assert.equal(interfaceTitle('kvp'), 'KVP');
});

test('a numbered step gets a marker, and the text keeps its address', () => {
  const tree = {type: 'root', children: [{type: 'heading', depth: 2, children: [{type: 'text', value: '2. Start it'}]}]};
  pageLayout()(tree, {path: '/r/docs/guide/x.md'});
  const [marker, words] = tree.children[0].children;
  assert.equal(marker.children[0].value, '2');
  assert.equal(words.value, ' Start it');
});

test('each type has a heading, and a signature links to it', () => {
  const value = '--- A number.\nexport type PlayerId = integer\n--- Two\n--- lines.\nexport type Scalar = string';
  const types = {
    type: 'root',
    children: [
      {type: 'heading', depth: 2, children: [{type: 'text', value: 'Types'}]},
      {type: 'code', lang: 'luau', value},
    ],
  };
  pageLayout()(types, {path: '/r/docs/api/README.md'});
  assert.deepEqual(types.children.slice(1).map((it) => it.value ?? it.children[0].value), [
    'PlayerId',
    '--- A number.\nexport type PlayerId = integer',
    'Scalar',
    '--- Two\n--- lines.\nexport type Scalar = string',
  ]);

  const page = {
    type: 'root',
    children: [
      {type: 'heading', depth: 2, children: [{type: 'text', value: 'Get'}]},
      {type: 'code', value: 'Get(of: PlayerId?): ()'},
    ],
  };
  pageLayout({base: '/b/', types: ['PlayerId']})(page, {path: '/r/docs/api/players.md'});
  assert.match(JSON.stringify(page), /"href":"\/b\/api\/#playerid"/);
});
