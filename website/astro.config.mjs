// The documentation website: Starlight around the Markdown files of docs/. `npm run dev` in this folder shows
// it; `npm run build` needs an installed Chrome, which draws the diagrams.
import fs from 'node:fs';
import path from 'node:path';
import {unified} from '@astrojs/markdown-remark';
import starlight from '@astrojs/starlight';
import {defineConfig, passthroughImageService} from 'astro/config';
import checkLinks from './src/check-links.mjs';
import githubMarkdown from './src/github-markdown.mjs';
import mermaid from './src/mermaid.mjs';
import {sidebar} from './src/nav.mjs';
import pageLayout from './src/page-layout.mjs';
import repoLinks from './src/repo-links.mjs';
import {base, repository, site} from './src/site.mjs';

// The names the API's page of types explains; signatures link to them.
const types = [...fs.readFileSync('../docs/api/README.md', 'utf8').matchAll(/^export type (\w+)/gm)].map((it) => it[1]);

export default defineConfig({
  site: site.origin,
  base,
  trailingSlash: 'always',
  publicDir: './static',
  // No page needs an image made, so no image library is used or published.
  image: {service: passthroughImageService()},
  markdown: {
    processor: unified({
      remarkPlugins: [
        [repoLinks, {root: path.resolve('..'), repository, base}],
        githubMarkdown,
        [pageLayout, {base, types}],
        mermaid,
      ],
    }),
  },
  // The font of the launcher is outside this folder.
  vite: {server: {fs: {allow: ['..']}}},
  integrations: [
    starlight({
      title: 'SixM',
      description: 'How to play on SixM, run a server and make resources.',
      favicon: '/favicon.svg',
      sidebar,
      routeMiddleware: './src/route.mjs',
      markdown: {processedDirs: ['../docs']},
      customCss: ['./src/style.css'],
      disable404Route: true,
      credits: false,
      components: {
        Footer: './src/components/Footer.astro',
        Header: './src/components/Header.astro',
        MarkdownContent: './src/components/MarkdownContent.astro',
        PageTitle: './src/components/PageTitle.astro',
        Sidebar: './src/components/Sidebar.astro',
      },
      expressiveCode: {
        themes: ['github-dark-default', 'github-light-default'],
        styleOverrides: {borderRadius: '6px', frames: {shadowColor: 'transparent'}},
        shiki: {langAlias: {cfg: 'txt'}},
        // Code wraps, so that none is cut off; the copy button has the line as it is written. No window is drawn
        // around commands.
        defaultProps: {wrap: true, overridesByLang: {'bash,sh,powershell': {frame: 'code'}}},
      },
    }),
    checkLinks(base),
    {
      name: 'sixm-font-license',
      hooks: {
        'astro:build:done': ({dir}) =>
          fs.copyFileSync('../apps/launcher/ui/fonts/OFL.txt', new URL('_astro/Overpass-OFL.txt', dir)),
      },
    },
  ],
});
