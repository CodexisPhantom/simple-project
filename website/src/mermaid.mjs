// Diagrams are drawn when the site is built, once for the light look and once for the dark one, so that no
// reader gets the library. It needs an installed Chrome, which GitHub's Ubuntu runners have.
import {createHash} from 'node:crypto';
import {createMermaidRenderer} from 'mermaid-isomorphic';

// The greys of the site. Mermaid's own would tint groups and put black behind the words on a line.
const colours = (background, shoulder, raised, text, border, line) => ({
  background,
  primaryColor: raised,
  primaryTextColor: text,
  primaryBorderColor: border,
  lineColor: line,
  clusterBkg: shoulder,
  clusterBorder: border,
  edgeLabelBackground: background,
  noteBkgColor: shoulder,
  noteBorderColor: border,
  noteTextColor: text,
});
const THEMES = {
  light: colours('#ffffff', '#f6f8f8', '#eef1f0', '#14171a', '#66747a', '#47535a'),
  dark: colours('#14171a', '#0f1214', '#1d2226', '#eef1f0', '#7f8a8f', '#a3adb1'),
};

const render = createMermaidRenderer({launchOptions: {channel: 'chrome'}});

export default function mermaid() {
  return async (tree) => {
    const found = [];
    const visit = (node) => {
      if (node.type === 'code' && node.lang === 'mermaid') found.push(node);
      node.children?.forEach(visit);
    };
    visit(tree);
    if (!found.length) return;

    const sources = found.map((it) => it.value);
    const drawn = {};
    for (const [look, colours] of Object.entries(THEMES)) {
      // The ids inside a drawing have to differ between all drawings of a page.
      const prefix = `d${createHash('sha256').update(sources.join()).digest('hex').slice(0, 8)}-${look}`;
      const results = await render(sources, {
        prefix,
        css: new URL('./diagram-font.css', import.meta.url),
        mermaidConfig: {
          theme: 'base',
          fontFamily: 'Overpass',
          themeVariables: {...colours, darkMode: look === 'dark', fontFamily: 'Overpass'},
          // Narrow columns, so that the words stay readable on a phone.
          sequence: {width: 100, actorMargin: 24, diagramMarginX: 8},
        },
      });
      drawn[look] = results.map((it) => {
        if (it.status === 'rejected') throw new Error(`a diagram does not draw: ${it.reason}`);
        return it.value;
      });
    }
    found.forEach((node, at) => {
      node.type = 'html';
      // Never smaller than three quarters of its size, so that the words stay readable: a phone scrolls it.
      const looks = ['light', 'dark']
        .map((look) => `<div class="diagram-${look}">${drawn[look][at].svg}</div>`)
        .join('');
      node.value = `<div class="diagram" role="group" aria-label="Diagram" tabindex="0"><div style="min-width:${Math.round(drawn.light[at].width * 0.75)}px">${looks}</div></div>`;
    });
  };
}
