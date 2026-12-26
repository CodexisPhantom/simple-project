import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {brokenLinks} from './check-links.mjs';

function site(t, files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sixm-site-'));
  t.after(() => fs.rmSync(dir, {recursive: true}));
  for (const [file, html] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), {recursive: true});
    fs.writeFileSync(path.join(dir, file), html);
  }
  return brokenLinks(dir, '/b/');
}

const page = '<h2 id="there">There</h2>';

test('links to files and anchors that are there pass', (t) => {
  const broken = site(t, {
    'index.html': '<a href="/b/a/">a</a> <a href="a/#there">b</a> <a href="/b/servers/">s</a> <a href="https://x.net/">x</a>',
    'a/index.html': `${page}<a href="#there">here</a> <a href="../">home</a><pre data-code="<a href='/no/'>"></pre>`,
  });
  assert.deepEqual(broken, []);
});

test('a broken link, a broken anchor and a link outside the site are reported', (t) => {
  const broken = site(t, {
    'index.html': '<a href="/b/gone/">g</a> <a href="/b/a/#nowhere">n</a> <img src="/c.png">',
    'a/index.html': page,
  });
  assert.deepEqual(broken, [
    'index.html: /b/gone/: no such file',
    'index.html: /b/a/#nowhere: no such anchor',
    'index.html: /c.png: outside /b/',
  ]);
});
