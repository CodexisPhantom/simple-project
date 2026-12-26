// The pages stay where they are in docs/, so that addresses keep working; only here are they grouped.
// A part is what its reader came to do, and its pages are in the order they are needed.
import fs from 'node:fs';
import path from 'node:path';

const page = (slug, label) => (label ? {slug, label} : {slug});
const overview = (slug) => page(slug, 'Overview');
const group = (label, items) => ({label, items});
// A page that belongs to another part, named here too.
const see = (slug, label) => ({link: `/${slug}/`, label, attrs: {'data-ref': true}});

const api = fs
  .readdirSync(path.resolve('../docs/api'))
  .filter((file) => file.endsWith('.md') && file !== 'README.md')
  .sort()
  .map((file) => page(`api/${file.slice(0, -3)}`));

export const sidebar = [
  group('How it works', [
    overview('guide/about'),
    page('guide/about/how-it-works'),
    page('guide/about/connection'),
    page('guide/about/status'),
    page('guide/about/glossary'),
  ]),
  group('Play', [
    overview('guide/players'),
    page('guide/players/quick-start'),
    group('Get set up', [
      page('guide/players/install'),
      page('guide/players/setup'),
      page('guide/players/layers'),
      page('guide/players/account'),
    ]),
    group('Join a server', [page('guide/players/find'), page('guide/players/join'), page('guide/players/trust')]),
    group('Change and remove', [page('guide/players/settings'), page('guide/players/updates')]),
    group('When something is wrong', [
      page('guide/players/problems', 'Messages of the launcher'),
      page('guide/players/reports'),
    ]),
    group('Privacy and rules', [page('guide/players/privacy'), page('legal/privacy'), page('legal/acceptable-use')]),
    // For testers who were asked to: at the end, not on a player's way.
    group('Help test SixM', [page('guide/test-in-game')]),
  ]),
  group('Run a server', [
    overview('guide/server-owner-guide'),
    group('Start', [
      page('guide/server/first-server'),
      page('guide/server/install-linux'),
      page('guide/server/install-windows'),
      page('guide/server/network'),
    ]),
    group('Set it up', [
      page('guide/server/common-changes'),
      page('guide/server/accounts'),
      page('guide/server/resources'),
      page('guide/server/admin'),
      see('guide/server/settings', 'All settings'),
    ]),
    group('Keep it running', [
      page('guide/server/monitoring'),
      page('guide/server/updates-backups'),
      page('guide/server/problems'),
    ]),
    group('Be found', [page('guide/server/server-lists')]),
    group('Central services', [
      page('guide/server/using-services'),
      page('guide/server/central-services'),
      page('guide/server/services-operator'),
    ]),
    group('Your duties', [
      page('guide/server/responsibilities'),
      see('legal/acceptable-use', 'Acceptable use'),
      see('legal/privacy', 'Privacy'),
    ]),
  ]),
  group('Make resources', [
    overview('guide/resource-developer-guide'),
    group('Learn', [
      page('guide/resources/getting-started'),
      page('guide/resources/first-resource'),
      page('guide/resources/how-resources-work'),
      page('guide/resources/coming-from-fivem'),
    ]),
    group('Write', [
      page('guide/resources/manifest'),
      page('guide/resources/scripts'),
      page('guide/resources/events'),
      page('guide/resources/permissions'),
      page('guide/resources/page'),
      page('guide/resources/cookbook'),
    ]),
    group('Check and ship', [page('guide/resources/testing'), page('guide/resources/shipping')]),
    see('api', 'Script API'),
  ]),
  group('Reference', [
    overview('guide/reference'),
    group('Programs and files', [
      page('guide/reference/programs'),
      page('guide/reference/settings-files'),
      page('guide/server/settings'),
      page('guide/reference/environment'),
      page('guide/reference/ports'),
    ]),
    group('Script API', [page('api', 'All interfaces'), ...api]),
  ]),
];

/** The parts, with the address of the first page of each, for the top of every page. */
export const parts = sidebar.map((part) => ({label: part.label, slug: part.items[0].slug}));

// Lessons in the order they are taken. The course replaces the sidebar of its pages.
export const courses = [
  {
    title: 'Play',
    lessons: ['guide/players/install', 'guide/players/setup', 'guide/players/trust', 'guide/players/join'],
  },
  {
    title: 'Run your first server',
    lessons: [
      'guide/server/first-server',
      'guide/server/network',
      'guide/server/accounts',
      'guide/server/resources',
      'guide/server/admin',
    ],
  },
  {
    title: 'Make your first resource',
    lessons: [
      'guide/resources/first-resource',
      'guide/resources/how-resources-work',
      'guide/resources/permissions',
      'guide/resources/testing',
      'guide/resources/shipping',
    ],
  },
];
