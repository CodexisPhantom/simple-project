import path from 'node:path';
import type {Config} from '@docusaurus/types';
import {themes} from 'prism-react-renderer';
import githubMarkdown from './src/github-markdown.mjs';
import repoLinks from './src/repo-links.mjs';

// The workflow takes both from GitHub, because the name of the repository may change.
const site = new URL(process.env.SIXM_SITE_URL || 'http://localhost:3000/');
const repository = process.env.SIXM_REPOSITORY_URL || 'https://github.com/CodexisPhantom/sixm';

const config: Config = {
  title: 'SixM',
  tagline: 'Multiplayer servers that anybody can run',
  url: site.origin,
  baseUrl: site.pathname.replace(/\/?$/, '/'),
  trailingSlash: true,
  favicon: 'favicon.svg',

  onBrokenLinks: 'throw',
  onBrokenAnchors: 'throw',
  onDuplicateRoutes: 'throw',
  markdown: {
    // `.md` is CommonMark, so that the pages read the same here and on GitHub.
    format: 'detect',
    mermaid: true,
    hooks: {onBrokenMarkdownLinks: 'throw', onBrokenMarkdownImages: 'throw'},
  },

  // The font of the launcher, with its license.
  staticDirectories: ['static', '../apps/launcher/ui/fonts'],

  presets: [
    [
      'classic',
      {
        docs: {
          // The pages stay where they are, nothing is copied into the site.
          path: '../docs',
          include: ['guide/**/*.md', 'api/**/*.md', 'legal/**/*.md'],
          exclude: ['**/examples/**'],
          routeBasePath: '/',
          sidebarPath: './sidebars.ts',
          breadcrumbs: true,
          // The index of the generated API is the link of its category, not one of its pages.
          sidebarItemsGenerator: async ({defaultSidebarItemsGenerator, ...args}) =>
            (await defaultSidebarItemsGenerator(args)).filter((it) => !('id' in it && it.id === 'api/README')),
          beforeDefaultRemarkPlugins: [
            [repoLinks, {root: path.resolve(__dirname, '..'), repository}],
            githubMarkdown,
          ],
        },
        blog: false,
        theme: {customCss: './src/css/custom.css'},
      },
    ],
  ],

  // Searches in the reader's browser, with an index made at build time.
  themes: [
    '@docusaurus/theme-mermaid',
    [
      '@easyops-cn/docusaurus-search-local',
      {docsDir: '../docs', docsRouteBasePath: '/', indexBlog: false, hashed: true, highlightSearchTermsOnTargetPage: true},
    ],
  ],

  plugins: [
    // The diagram theme asks for an optional layout package that no diagram here uses.
    () => ({
      name: 'no-elk-layout',
      configureWebpack: () => ({resolve: {alias: {'@mermaid-js/layout-elk': false as const}}}),
    }),
  ],
  themeConfig: {
    colorMode: {respectPrefersColorScheme: true},
    mermaid: {
      // One grey theme: the style sheet turns it dark. A diagram means nothing by colour.
      theme: {light: 'neutral', dark: 'neutral'},
      // Narrow columns, so that the words stay readable on a phone.
      options: {fontFamily: 'Overpass, system-ui, sans-serif', sequence: {width: 100, actorMargin: 24, diagramMarginX: 8}},
    },
    navbar: {
      title: 'SixM',
      items: [
        {type: 'docSidebar', sidebarId: 'about', label: 'How it works', position: 'left'},
        {type: 'docSidebar', sidebarId: 'play', label: 'Play', position: 'left'},
        {type: 'docSidebar', sidebarId: 'server', label: 'Run a server', position: 'left'},
        {type: 'docSidebar', sidebarId: 'resources', label: 'Make resources', position: 'left'},
        {type: 'docSidebar', sidebarId: 'reference', label: 'Reference', position: 'left'},
        {href: 'pathname:///servers/', label: 'Server list', position: 'left', target: '_self'},
        {href: repository, label: 'GitHub', position: 'right'},
      ],
    },
    footer: {
      links: [
        {label: 'Acceptable use', to: '/legal/acceptable-use/'},
        {label: 'Privacy', to: '/legal/privacy/'},
        {label: 'License', href: `${repository}/blob/dev/LICENSE`},
      ],
      copyright:
        'SixM is source-available under the PolyForm Noncommercial License 1.0.0. Commercial use needs an agreement with the owners.',
    },
    prism: {
      theme: themes.vsLight,
      darkTheme: themes.vsDark,
      additionalLanguages: ['bash', 'ini', 'lua', 'toml'],
    },
  },
};

export default config;
