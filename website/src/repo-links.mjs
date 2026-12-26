// The texts link to each other and to files of the repository with relative paths, which work on GitHub.
// Here a link to another page becomes its address on the site, a link to any other file of the repository
// becomes its address on GitHub, and a link to a file that is not there stops the build.
import fs from 'node:fs';
import path from 'node:path';
import {PAGE, route} from './pages.mjs';

export default function repoLinks({root, repository, base}) {
  return (tree, file) => {
    const visit = (node) => {
      if (node.type === 'link' || node.type === 'definition') {
        node.url = rewrite(node.url, file.path);
      }
      node.children?.forEach(visit);
    };
    visit(tree);
  };

  function rewrite(url, from) {
    // Anchors of the same page, addresses with a scheme and site paths are not ours to change.
    if (/^([a-z][a-z0-9+.-]*:|#|\/)/i.test(url)) return url;
    const [, link, anchor = ''] = url.match(/^([^#]*)(#.*)?$/);
    const target = path.resolve(path.dirname(from), decodeURIComponent(link));
    const inside = path.relative(root, target).split(path.sep).join('/');
    const stats = fs.statSync(target, {throwIfNoEntry: false});
    if (!stats || inside.startsWith('..')) {
      throw new Error(`${path.relative(root, from)}: no file at the link ${url}`);
    }
    // The anchor of a page is checked on the built site (check-links.mjs).
    if (stats.isFile() && PAGE.test(inside)) return `${base}${route(inside.slice('docs/'.length))}/${anchor}`;
    // shortcut: the anchor of a link into another file of the repository is not checked. Check it here
    // if such links break.
    return `${repository}/${stats.isDirectory() ? 'tree' : 'blob'}/dev/${inside}${anchor}`;
  }
}
