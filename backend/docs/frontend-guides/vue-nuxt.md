# Author: ahura
# Connecting Vue 3 / Nuxt 3 to STT-BE

## 1. SSR SEO & Schema.org Hydration in Nuxt 3

Fetch `/api/v1/public/seo/organizations/${orgId}` inside `useAsyncData` and bind `useSeoMeta` plus `useHead`:

```ts
const route = useRoute();
const config = useRuntimeConfig();

const { data: seo } = await useAsyncData(`seo-org-${route.params.orgId}`, () =>
  $fetch(`${config.sttBeInternalUrl}/api/v1/public/seo/organizations/${route.params.orgId}`),
);

if (seo.value) {
  useSeoMeta({
    title: seo.value.title,
    description: seo.value.meta_description,
    ogTitle: seo.value.open_graph["og:title"],
    ogDescription: seo.value.open_graph["og:description"],
    ogUrl: seo.value.open_graph["og:url"],
    twitterCard: "summary_large_image",
    robots: seo.value.robots,
  });

  useHead({
    link: [{ rel: "canonical", href: seo.value.canonical_url }],
    script: [
      {
        type: "application/ld+json",
        innerHTML: JSON.stringify(seo.value.json_ld_graph),
      },
    ],
  });
}
```

## 2. `$fetch` Interceptor for CSRF & Idempotency

Create `plugins/sttBeFetch.ts` storing `csrf_token` in a `useState<string | null>("csrf")` ref populated from `/api/v1/auth/login` or `/api/v1/me`, and attach `X-CSRF-Token` + `credentials: "include"` on mutating calls.
