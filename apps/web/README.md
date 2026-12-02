# Runory Web

Runory Web is the public landing page, optional cloud-sync account portal, and operations console. It is intentionally isolated from the Tauri client and never decrypts synced infrastructure data.

## Local development

1. Copy `.env.example` to `.env.local` and set the Supabase project values.
2. Apply the repository Supabase migrations.
3. Run `pnpm --dir apps/web dev` from the repository root.

Required variables:

- `NEXT_PUBLIC_SUPABASE_URL`
- `NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY`
- `SUPABASE_SECRET_KEY` (server-only)
- `RUNORY_APP_ORIGIN` (exact trusted origin, without a path)

## Landing page

The public homepage is available at `/zh-CN` and `/en-US`. Its content lives in
`src/lib/landing-copy.ts`; styles are scoped to `.landing` so account pages keep
their own theme. The workspace and AI tours use explicitly labeled sample data
and never establish connections or execute commands. Platform selection explains
package formats and links installer URLs from the published release catalog
(or GitHub Releases when no published catalog exists).

Run `pnpm --dir apps/web test`, `lint`, `typecheck`, and `build` from the workspace
root (the tests reuse the workspace's Vitest and jsdom dependencies). On Windows,
if another process holds `.next` files open, set `RUNORY_WEB_BUILD_DIR` to a fresh
directory such as `.next-validation` for both the build and subsequent `start`.

Public search pages are generated in both `zh-CN` and `en-US` for `/product`,
`/ssh`, `/operations`, `/ai`, `/security`, and `/download`. Keep the matching
content, metadata, keywords, canonical paths, language alternates, FAQs, and
structured data together in `src/lib/marketing-pages.ts`. `sitemap.ts` includes
only public marketing routes; authentication, account, and administration pages
are excluded from indexing.

## Release catalog

Platform owners manage website download links at `/[locale]/admin/releases`:

1. Build installers with the existing GitHub Actions publish workflow (or local release build).
2. Host the packages on GitHub Releases (or another https origin).
3. Create a draft release in the operations console, paste the four platform URLs, then Publish and Set as latest.

The homepage and `/download` automatically read the latest published release from the GitHub Releases API (falling back to the newest published prerelease if no stable release exists yet, and then to the Supabase `app_releases` catalog if GitHub has no published release). Desktop automatic updates still use GitHub `latest.json` as documented in `docs/DESKTOP_UPDATES.md` and are not controlled by this catalog.

`support_viewer` admins can inspect releases but cannot create or change them. Account administration remains read-only.

## Cloudflare Workers (vinext)

Runory Web runs on Cloudflare Workers via `vinext` and `@cloudflare/vite-plugin` (`vite.config.ts`, `cloudflare.config.ts`):

- Local Workers dev: `pnpm --dir apps/web dev:vinext`
- Production Workers build: `pnpm --dir apps/web build:vinext`
- Local Workers preview: `pnpm --dir apps/web start:vinext`
- Deploy to Cloudflare Workers: `pnpm --dir apps/web deploy:vinext`

Configure the environment variables above (plus optional `GITHUB_TOKEN` for higher GitHub API rate limits) as Cloudflare Worker variables/secrets, and add the deployed HTTPS origin's auth callback URLs to the Supabase Auth redirect allow list.

Optional: set `MARKETPLACE_ADMIN_TOKEN` for CI/scripted plugin publishes (`x-runory-marketplace-token` header). Owners can also publish from `/[locale]/admin/store`.

## Plugin Marketplace API

Desktop Discover uses the website HTTP API (default `marketplaceUrl=https://runory.app`):

- Public: `/api/v1/plugins`, versions, download, publisher keys, revocations
- Admin: `/api/v1/admin/publish` (platform owner session or admin token)

Apply migration `20260918090000_web_plugin_marketplace.sql` before using Store / API. Packages are stored in the private Supabase Storage bucket `plugin-packages`. Signature verification remains in the desktop Core.

## First platform administrator

The web application deliberately cannot promote an account. After applying the migrations, register the first confirmed user through the Supabase SQL Editor:

```sql
insert into public.platform_admins (user_id, role, created_by)
values ('<confirmed-auth-user-uuid>', 'owner', '<confirmed-auth-user-uuid>');
```

Subsequent administration remains a database-controlled operation until a separately reviewed privilege-management workflow is implemented.
