// Reads the built site: every link, picture and style sheet points at a file that is there, and every anchor
// at an element with that id. Anything else stops the build.
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';

const TAG = /<[a-zA-Z][^\s/>]*(?:\s+[^\s=/>]+(?:=(?:"[^"]*"|'[^']*'|[^\s>]+))?)*\s*\/?>/g;
const ATTRIBUTE = /\s(id|href|src)="([^"]*)"/g;
// Put beside the site by the workflow (server list) and by the search after the build.
const ELSEWHERE = /^(servers|pagefind)(\/|$)/;

export function brokenLinks(dir, base) {
  const pages = new Map();
  for (const file of fs.readdirSync(dir, {recursive: true})) {
    if (!file.endsWith('.html')) continue;
    const html = fs.readFileSync(path.join(dir, file), 'utf8').replace(/(<(script|style)\b[^>]*>)[\s\S]*?(<\/\2>)/g, '$1$3');
    const ids = new Set();
    const links = [];
    for (const [tag] of html.matchAll(TAG)) {
      for (const [, name, value] of tag.matchAll(ATTRIBUTE)) {
        if (name === 'id') ids.add(value);
        else links.push(value.replaceAll('&amp;', '&'));
      }
    }
    pages.set(file.split(path.sep).join('/'), {ids, links});
  }

  const broken = [];
  for (const [file, {links}] of pages) {
    const from = new URL(base + file.replace(/(^|\/)index\.html$/, '$1'), 'http://site');
    for (const link of links) {
      if (/^([a-z][a-z0-9+.-]*:|\/\/)/i.test(link)) continue;
      const url = new URL(link, from);
      const report = (why) => broken.push(`${file}: ${link}: ${why}`);
      if (!url.pathname.startsWith(base)) {
        report(`outside ${base}`);
        continue;
      }
      let target = decodeURIComponent(url.pathname.slice(base.length));
      if (ELSEWHERE.test(target)) continue;
      if (target === '' || target.endsWith('/')) target += 'index.html';
      if (!fs.statSync(path.join(dir, target), {throwIfNoEntry: false})?.isFile()) report('no such file');
      else if (url.hash && pages.has(target) && !pages.get(target).ids.has(decodeURIComponent(url.hash.slice(1)))) {
        report('no such anchor');
      }
    }
  }
  return broken;
}

export default function checkLinks(base) {
  return {
    name: 'sixm-check-links',
    hooks: {
      'astro:build:done': ({dir}) => {
        const broken = brokenLinks(fileURLToPath(dir), base);
        if (broken.length) throw new Error(`Broken links:\n${broken.join('\n')}`);
      },
    },
  };
}
