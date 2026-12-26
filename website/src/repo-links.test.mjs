import assert from 'node:assert/strict';
import path from 'node:path';
import {test} from 'node:test';
import repoLinks from './repo-links.mjs';

const root = path.resolve(import.meta.dirname, '../..');
const page = path.join(root, 'docs/guide/resource-developer-guide.md');

function rewritten(url) {
  const tree = {type: 'root', children: [{type: 'link', url, children: []}]};
  repoLinks({root, repository: 'https://example.net/r', base: '/b/'})(tree, {path: page});
  return tree.children[0].url;
}

test('links between pages become addresses of the site, links to other files go to GitHub', () => {
  assert.equal(rewritten('../api/README.md'), '/b/api/');
  assert.equal(rewritten('resources/scripts.md#threads'), '/b/guide/resources/scripts/#threads');
  assert.equal(rewritten('#8-tests'), '#8-tests');
  assert.equal(rewritten('https://luau.org'), 'https://luau.org');
  assert.equal(rewritten('../plan/ui.md#7'), 'https://example.net/r/blob/dev/docs/plan/ui.md#7');
  assert.equal(rewritten('examples/'), 'https://example.net/r/tree/dev/docs/guide/examples');
  assert.equal(rewritten('../../LICENSE'), 'https://example.net/r/blob/dev/LICENSE');
});

test('a link to a file that is not there stops the build', () => {
  assert.throws(() => rewritten('gone.md'), /no file at the link gone\.md/);
  assert.throws(() => rewritten('../../../outside'), /no file at the link/);
});
