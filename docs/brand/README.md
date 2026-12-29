# Milestones Brand Guide

Milestones is management for long-term projects. Its look is light and calm: a Cloud tile, Slate for the clip and the wordmark, and one warm colour, **Tangerine**, for work that is finished. Headings use Outfit and body text uses Inter.

In the repo, this guide and its folders live in `docs/brand/`.

## Logo

The mark is a clipboard with three progress bars, one for each part of a plan. The top part is finished, in Tangerine. The other two are still filling up, in Slate. The main logo is the clipboard on its own, with no tile. A square version, with the clipboard on a light Cloud tile, is there for places that only take a square picture.

## What's inside

Files ending in `-light` or `-white` are for dark backgrounds.

- `logo/svg` and `logo/png`: the logo in every form. PNGs are 1024 px for square files and 4x for wide ones.
  - `milestones-icon`: the main logo, the clipboard alone, for light backgrounds. `-on-dark` is for dark backgrounds.
  - `milestones-icon-square`: the clipboard on a Cloud tile, for places that need a square. `-square-dark` is on a Slate tile.
  - `milestones-wordmark` / `-light`: "milestones" in Outfit SemiBold, outlined.
  - `milestones-lockup` / `-light`: icon plus wordmark, for headers, the README and store pages.
  - `milestones-monochrome` / `-white`: one colour on transparent, for print and stamps.
- `icons`: the clipboard alone from 16 to 1024 px (`icon-*`), the square version at the same sizes (`icon-square-*`), `favicon.ico` (16, 32, 48), `favicon.svg` (a bigger board with two thick bars so it reads at 16 px, follows light and dark), `apple-touch-icon-180.png` and `.svg` (full bleed, iOS rounds it), `android-chrome-192/512.png`, `maskable.svg` and `maskable-192/512.png` (mark inside the 80% safe zone), `monochrome.svg` and `monochrome-432.png` (Android themed icon).
- `social`: `github-avatar-500` and `banner-1280x640` (repo social preview, README header), SVG and PNG.
- `colors`: `tokens.css` (CSS `light-dark()` variables), `tokens.json`, `palette.svg` and `palette.png`.
- `scripts/milestones-build-kit.py`: builds every file above from one geometry. `python3 milestones-build-kit.py OUT_DIR Outfit.ttf Inter-Medium.otf` (needs fonttools, cairosvg and Pillow; Outfit is the variable font from google/fonts).

## Quick use

Repo social preview: Settings, General, Social preview, upload `social/banner-1280x640.png`.

Web `<head>`:

```html
<link rel="icon" href="/favicon.ico" sizes="any">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon-180.png">
<link rel="manifest" href="/manifest.webmanifest">
```

Web manifest icons:

```json
"icons": [
  { "src": "/android-chrome-192.png", "sizes": "192x192", "type": "image/png" },
  { "src": "/android-chrome-512.png", "sizes": "512x512", "type": "image/png" },
  { "src": "/maskable-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" },
  { "src": "/monochrome.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "monochrome" }
]
```

README header:

```html
<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/logo/svg/milestones-icon-on-dark.svg" />
  <img src="docs/brand/logo/svg/milestones-icon.svg" width="88" height="88" alt="" />
</picture>

# Milestones

</div>
```

### Rules

- Use the clipboard alone by default. Use the square version only where a square picture is required.
- Clear space around the logo is at least a quarter of its width.
- Smallest sizes: icon 16 px (use `icons/favicon.svg` at 48 px and below), lockup 120 px wide.
- The wordmark is lowercase ("milestones"). In running text the name is "Milestones". The org is always "Host39", capital H, and "homelab" is one word.
- Use the files as they are. Don't stretch, rotate, add shadows or gradients, or recolour outside the palette.
- Keep the bars in order, longest at the top. Only the finished bar is Tangerine.

## Colour

| Name | Hex | Use |
| --- | --- | --- |
| Cloud | #F8FAFC | Tile, page background |
| Slate | #334155 | Clip, wordmark, bars in progress |
| Haze | #CBD5E1 | Board edge, empty part of a bar |
| Tangerine | #F97316 | The finished bar (artwork only, never text) |
| Orange text | #C2410C | App accent on light: buttons, links |
| Orange on dark | #FB923C | App accent on dark |
| Night | #0F172A | Dark backgrounds |

Every text token in `colors/tokens.css` is 4.5:1 or more on its canvas and surface. Tangerine stays in artwork, since it is under 4.5:1 on light backgrounds.

## Type

- Headings: Outfit SemiBold (600).
- Body and interface: Inter, 400 and 500.
- The wordmark is outlined, so it needs no font installed.

## Branding Permissions

See [BRANDING.md](../../BRANDING.md) for logo and icon reuse, including in forks.
