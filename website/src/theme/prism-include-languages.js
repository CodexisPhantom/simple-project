import original from '@theme-original/prism-include-languages';

// Prism has no Luau of its own, and Lua colours nearly all of it.
export default function prismIncludeLanguages(PrismObject) {
  original(PrismObject);
  PrismObject.languages.luau = PrismObject.languages.lua;
}
