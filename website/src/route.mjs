// A page shows the sidebar of its own part only, and previous and next stay inside it. A lesson shows its
// course instead.
import {defineRouteMiddleware} from '@astrojs/starlight/route-data';
import {courses} from './nav.mjs';

const links = (entries) => entries.flatMap((it) => (it.type === 'group' ? links(it.entries) : [it]));

export const onRequest = defineRouteMiddleware((context) => {
  const route = context.locals.starlightRoute;
  const part = route.sidebar.find(
    (group) => group.type === 'group' && links([group]).some((it) => it.isCurrent && !it.attrs['data-ref']),
  );
  if (!part) return;
  route.part = part.label;
  route.sidebar = part.entries;
  let order = links(part.entries).filter((it) => !it.attrs['data-ref']);

  const course = courses.find((it) => it.lessons.includes(route.id));
  if (course) {
    const all = links(part.entries);
    order = course.lessons.map((slug) => all.find((it) => new URL(it.href, context.url).pathname.endsWith(`/${slug}/`)));
    route.course = {title: course.title, lessons: order, at: course.lessons.indexOf(route.id)};
  }
  const at = order.findIndex((it) => it.isCurrent);
  route.pagination = {prev: order[at - 1], next: order[at + 1]};
});
