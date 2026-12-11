# Author: ahura
# Connecting SvelteKit to STT-BE

## 1. Server Load & Cookie Forwarding (`src/hooks.server.ts`)

Forward the `__Host-stt_be_sid` cookie on server-side `fetch` calls targeting `STT-BE`:

```ts
import type { HandleFetch } from "@sveltejs/kit";

export const handleFetch: HandleFetch = async ({ event, request, fetch }) => {
  if (request.url.startsWith(process.env.STT_BE_INTERNAL_URL ?? "")) {
    const cookie = event.request.headers.get("cookie");
    if (cookie) {
      request.headers.set("cookie", cookie);
    }
  }
  return fetch(request);
};
```

## 2. `<svelte:head>` 100/100 SEO Binding (`+page.server.ts` & `+page.svelte`)

Load `/api/v1/public/seo/organizations/${params.orgId}/courses/${params.courseId}` in `+page.server.ts` and render `<title>{data.seo.title}</title>`, `<meta name="description" content={data.seo.meta_description} />`, `<link rel="canonical" href={data.seo.canonical_url} />`, and `{@html '<script type="application/ld+json">' + JSON.stringify(data.seo.json_ld_graph) + '</script>'}`.
