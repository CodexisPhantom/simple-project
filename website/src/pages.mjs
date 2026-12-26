// The pages are the Markdown files of docs/, where they are. They carry no front matter, which GitHub would
// show as a table: the title is the first heading, and README.md is the page of its folder.
import fs from 'node:fs';
import {glob} from 'astro/loaders';

export const PAGES = ['guide/**/*.md', 'api/**/*.md', 'legal/**/*.md', '!**/examples/**'];
export const PAGE = /^docs\/(guide|api|legal)\/(?!.*\/examples\/).*\.md$/;

/** The address of a page below the root of the site, from its path below docs/. */
export const route = (file) => file.replace(/\.md$/, '').replace(/(^|\/)README$/, '');

export function title(text, file) {
  const prose = text.replace(/^(```|~~~)[\s\S]*?^\1/gm, '');
  const heading = prose.match(/^# (.+)$/m)?.[1];
  if (!heading) throw new Error(`${file}: a page starts with its title, "# ..."`);
  return heading.replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/`/g, '');
}

const NAMES = {kvp: 'KVP', ui: 'UI'};

/** The title of an interface of the script API, which the generator names as in code: "server-entities". */
export function interfaceTitle(name) {
  return NAMES[name] ?? name[0].toUpperCase() + name.slice(1).replaceAll('-', ' ');
}

export function pages() {
  const files = glob({base: '../docs', pattern: PAGES, generateId: ({entry}) => route(entry)});
  return {
    name: 'sixm-pages',
    load: (context) =>
      files.load({
        ...context,
        parseData: (props) => {
          const text = fs.readFileSync(props.filePath, 'utf8');
          let name = title(text, props.filePath);
          if (/^api\/(?!$)/.test(props.id)) name = interfaceTitle(name);
          return context.parseData({...props, data: {...props.data, title: name}});
        },
      }),
  };
}
