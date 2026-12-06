# Desktop dashboard: Tailwind + shadcn/ui → Astryx (StyleX) (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. Fake backend plus the Mac's own controller:
**no mobile ABI change**, no new contract, no snapshot change.

## Why

The user's instruction was to stop owning widgets: replace the vendored shadcn/ui
primitives and Tailwind utilities with **Astryx** (`@astryxdesign/*`, Meta's open-source
design system), directly, without a spike, and keep the desktop lane moving in parallel
afterwards. Astryx ships real controls (`Button`, `TextInput`, `Badge`, `Card`,
`Banner`, `Heading`, `Text`, `Stack`) and a theme package; the project keeps only page
layout.

## What changed

| Area | Before | After |
|---|---|---|
| Controls | shadcn/ui vendored in `src/components/ui/*`, `cn()` + `class-variance-authority` | `@astryxdesign/core` components; no vendored copies |
| Styling | Tailwind v4 (`@tailwindcss/vite`, `@import "tailwindcss"`, `@theme inline`) | StyleX compiled by `@astryxdesign/build`'s Vite plugin (`astryxStylex`) |
| Theme | shadcn neutral tokens in `src/styles.css` | `@astryxdesign/theme-neutral`, generated into `src/astryx-themes.ts` by `astryx theme add neutral`; `Theme` provider mounted in `src/main.tsx` |
| Page layout | Tailwind utility strings (`ROW`, `MONO`, `LIST`, …) | `src/styles.css` keeps only structural classes (`.page`, `.sections`, `.row`, `.kv`, `.plain-list`, `.list-row`, `.log`) that read Astryx's own tokens (`--spacing-*`, `--color-text-*`, `--font-family-code`, `--radius-container`) |
| Toolchain | vite 7, vitest 3, `@vitejs/plugin-react` 5 | vite 8, vitest 5, `@vitejs/plugin-react` 6 — required by `@astryxdesign/build`'s peer range (`vite ^8.1.3`) |

Every `data-testid` on the pinned machine surface is unchanged (`phase`,
`host-platform`, `adapter-state`, `adapter-name`, `scan-auth`, `link-auth`,
`advertisement`, `connection`, `characteristic`, `characteristic-controls`,
`characteristic-write`, `descriptor`, `descriptor-write`, `device`, `log-line`). That
is the point of the surface: the scene driver addresses it by test id, so the whole
feature lane kept running through the rewrite.

Astryx forwards `data-*` through `BaseProps`, and `TextInput` spreads its rest props
onto the real `<input>`, so the driver's native-setter `type` step still reaches the
element it means. `io` and `descriptor` prove it: both type into `TextInput` now.

## Two CSP consequences, both closed

**1. Inline `<style>` from the layer split.** `astryxStylex` prepends
`<style>@layer reset, astryx-base, astryx-theme, product;</style>` to `index.html` in a
`writeBundle` hook. The daemon serves `style-src 'self'` with no `unsafe-inline`, so
that statement would be dropped at runtime and the cascade-layer order would be left to
document order. The chosen fix keeps the policy strict:

- `src/styles.css` declares the same `@layer …` statement first (a `@layer` statement is
  legal before `@import`);
- a small `writeBundle` plugin (`blehub-externalize-layer-statement` in
  `vite.config.ts`, ordered after Astryx's) strips the inline copy and **fails the build**
  if any other inline `<style>` or `style=` remains;
- `examples/desktop/cli/src/http_tests.rs` now asserts the served page carries no
  `<style>` whenever it is a built document, so a regression is a red test rather than a
  silently unstyled page.

The emitted CSS still establishes the order (`@layer reset`, then `astryx-base`, then
`astryx-theme`, then `product`, in the first stylesheet in document order), so the
minifier dropping the now-redundant statement is not a behaviour change.

A new Playwright test (`the strict CSP keeps the dashboard's stylesheet and fonts`)
asks the daemon-served page in real Chrome for a StyleX token on `<html>`, for the theme
font, and for zero CSP violations, so the policy is now checked against a rendered
document rather than only in the document text. Note that `npm run dev` is *not* CSP
clean: Vite's HMR client is an inline module and Astryx injects its dev runtime; the
daemon never serves the dev server, and the production path is the one guarded above.

**2. Fonts.** The neutral theme ships Figtree (8 `woff2` files, 75 kB total) as hashed
same-origin assets. `default-src 'none'` would have blocked them, so the daemon CSP gained
`font-src 'self'`. Nothing else was relaxed; `build.rs` already mapped `woff2` to
`font/woff2`.

## Cost, stated honestly

The bundle is larger, because a full component library compiled from source is a real
dependency:

| Asset | Before | After |
|---|---|---|
| CSS | 16.9 kB (gzip 4.1 kB) | 312.1 kB (gzip 51.1 kB) |
| JS entry | 273.9 kB (gzip 85.0 kB) | 661.2 kB (gzip 208.5 kB) |
| Fonts | — | 75 kB of `woff2` |

For a locally served, single-user dashboard over loopback this is acceptable; it is
recorded here so a later "why is the binary bigger" question has an answer. The build is
also slower (~9 s, 3294 modules, StyleX transform dominating) — still a build-time cost
only.

## Validation (all run in this session)

| Check | Result |
|---|---|
| `npm run typecheck` (`tsc --noEmit`) | pass |
| `npm test` (Vitest: 10 reducer + 3 transport) | 13 passed |
| `npm run build` (`tsc` + `vite build`) | pass; no inline style in `dist/index.html` |
| `desktop::web-e2e` (Playwright, real Chrome, real `bleng-desktop serve`) | 4 passed, including a CSP test: no policy violation, a StyleX token resolved on `<html>`, and Figtree loaded under `font-src 'self'` |
| `cargo test -p bleng-session -p bleng-host` | 26 + 3 passed (includes the new no-inline-`<style>` assertion) |
| `desktop::scenes` (8 fake feature scenes, in-process window driver) | all 8 passed, 3.8 s total |
| `desktop::apple-window-build` + `radio-ready` | passed (`powered_on`, both authorizations) |
| `radio-scan` (real Mac controller, Apple backend) | passed (8 steps, 5.2 s) |
| `radio-connect` / `radio-gatt` (real nRF52840 DK) | passed (1 963 ms / 2 800 ms); see [`2026-11-27-desktop-radio-peer.md`](2026-11-27-desktop-radio-peer.md) |

`radio-connect` / `radio-gatt` were not re-run: the nRF52840 DK is still not advertising
under its declared name, so both fail closed at peer lookup for a reason that predates this
change (they are not UI evidence either way).

## Not proven here

- A human looking at the window. The scene lane proves behaviour and the pinned surface,
  not visual quality; the theme is Astryx's default neutral, not a designed brand.
- Windows/Linux: unchanged, still deferred.

Two follow-ups landed the same day and are recorded separately: the radio peer lane
(`radio-connect`/`radio-gatt` against the DK) in
[`2026-11-27-desktop-radio-peer.md`](2026-11-27-desktop-radio-peer.md), and the move from
npm to pnpm in [`2026-11-27-desktop-pnpm.md`](2026-11-27-desktop-pnpm.md).
