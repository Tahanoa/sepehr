# Author: ahura
# Connecting Next.js (App Router) to STT-BE

## 1. Environment Configuration

Configure your Next.js server and public origins (`STT_BE_ALLOWED_ORIGINS` on `stt-be-api` must include your frontend origin):

```ini
STT_BE_INTERNAL_URL=http://127.0.0.1:3000
NEXT_PUBLIC_STT_BE_URL=https://api.stt-be.local
```

## 2. 100/100 SSR Metadata & Schema.org JSON-LD (`app/public/orgs/[orgId]/page.tsx`)

Consume `GET /api/v1/public/seo/organizations/{org_id}` directly in `generateMetadata` and inject the `json_ld_graph` block for Google Rich Results and AI search citations:

```tsx
import type { Metadata } from "next";
import type { SeoPayloadDto } from "@stt-be/client";

async function fetchOrgSeo(orgId: string): Promise<SeoPayloadDto> {
  const res = await fetch(
    `${process.env.STT_BE_INTERNAL_URL}/api/v1/public/seo/organizations/${orgId}`,
    { next: { revalidate: 300 } },
  );
  if (!res.ok) throw new Error("Public organization not found");
  return res.json();
}

export async function generateMetadata({
  params,
}: {
  params: Promise<{ orgId: string }>;
}): Promise<Metadata> {
  const { orgId } = await params;
  const seo = await fetchOrgSeo(orgId);
  return {
    title: seo.title,
    description: seo.meta_description,
    alternates: {
      canonical: seo.canonical_url,
      languages: Object.fromEntries(
        seo.hreflang_alternates.map((h) => [h.hreflang, h.href]),
      ),
    },
    robots: seo.robots,
    openGraph: {
      title: seo.open_graph["og:title"],
      description: seo.open_graph["og:description"],
      url: seo.open_graph["og:url"],
      siteName: seo.open_graph["og:site_name"],
      type: "website",
    },
    twitter: {
      card: "summary_large_image",
      title: seo.twitter_card["twitter:title"],
      description: seo.twitter_card["twitter:description"],
    },
  };
}

export default async function PublicOrgPage({
  params,
}: {
  params: Promise<{ orgId: string }>;
}) {
  const { orgId } = await params;
  const seo = await fetchOrgSeo(orgId);
  return (
    <main>
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: JSON.stringify(seo.json_ld_graph) }}
      />
      <h1>{seo.title}</h1>
      <p>{seo.geo_citation_summary}</p>
    </main>
  );
}
```

## 3. Proxy `/robots.txt` and `/sitemap.xml`

Forward Next.js route handlers (`app/robots.txt/route.ts` and `app/sitemap.xml/route.ts`) to `${process.env.STT_BE_INTERNAL_URL}/robots.txt` and `/sitemap.xml` to preserve `ETag` and `Cache-Control` headers.

## 4. Resilient Low-Bandwidth Player (`hls.js`)

Use the `low_bandwidth_hints` object returned by `authorizeVodPlayback(assetId)`:

```ts
import Hls from "hls.js";
import { SttBeClient } from "@stt-be/client";

export async function attachResilientStream(
  client: SttBeClient,
  assetId: string,
  videoEl: HTMLVideoElement,
) {
  const grant = await client.authorizeVodPlayback(assetId);
  const hints = grant.low_bandwidth_hints;

  const hls = new Hls({
    abrEwmaDefaultEstimate: hints.recommended_start_bandwidth_bps,
    fragLoadingTimeOut: hints.frag_timeout_ms,
    manifestLoadingTimeOut: 10000,
    maxBufferLength: 30,
    xhrSetup: (xhr) => {
      xhr.withCredentials = true;
    },
  });

  hls.loadSource(grant.master_playlist_url);
  hls.attachMedia(videoEl);
}
```
