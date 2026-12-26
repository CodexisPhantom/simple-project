// Where the site is published and what it links to. The workflow takes both from GitHub, because the name of
// the repository may change.
export const site = new URL(process.env.SIXM_SITE_URL || 'http://localhost:4321/');
export const base = site.pathname.replace(/\/?$/, '/');
export const repository = process.env.SIXM_REPOSITORY_URL || 'https://github.com/CodexisPhantom/sixm';
