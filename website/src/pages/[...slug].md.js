// Every page as the Markdown it is written in, at its path in docs/, so that its relative links still work.
import {getCollection} from 'astro:content';

export async function getStaticPaths() {
  const pages = await getCollection('docs');
  return pages.map((page) => ({
    params: {slug: page.filePath.replace(/^\.\.\/docs\/|\.md$/g, '')},
    props: {text: page.body},
  }));
}

export const GET = ({props}) => new Response(props.text, {headers: {'Content-Type': 'text/markdown; charset=utf-8'}});
