---
name: brand-kit
description: Layout of a repo's brand kit (`docs/brand`) and the README header that shows it. Use when adding, replacing, or reviewing a brand kit, logo, or README header in this repo or a repo made from this template.
---

# Brand Kit

Every repo made from this template carries its brand the same way: the kit lives in `docs/brand`, and the README opens with the kit's icon. This repo is the reference; copy its layout.

## Making a Kit

1. Show sample logos first and let the owner pick one. Build nothing else before the choice.
2. Build the full kit around the chosen logo only: every shape and size listed below.
3. Commit the kit to `docs/brand`, then add or update the README header.

## README Header

The README starts like this, everything centered, nothing above it:

```markdown
<!-- markdownlint-disable MD033 MD041 -->

<div align="center">

<img src="docs/brand/logo/svg/<name>-icon.svg" width="88" height="88" alt="" />

# <Title>

[![Status](https://img.shields.io/badge/...)](...)
[![License](https://img.shields.io/badge/license-...)](./LICENSE)

</div>

<One paragraph that says what the project is.>
```

- Icon, then title, then badges, then the description and the rest of the README.
- The icon is `docs/brand/logo/svg/<name>-icon.svg` at 88 x 88. `<name>` is the kit's file prefix (`milestones` here).
- The title uses the product name as the kit spells it, which may differ from the repo name.
- Badges link to things that exist: no License badge without a license file, no CI badge without CI. A repo with nothing else gets a Status badge.

## Brand Folder

`docs/brand` holds only:

| Path | Contents |
| --- | --- |
| `README.md` | What the folder holds: files, quick use, icon sizes, colors, typography, usage rules |
| `logo/svg`, `logo/png` | `<name>-icon` (the main logo), `-icon-light`, `-lockup`, `-wordmark`, `-monochrome` (with `-white` variants), `-favicon`, `-maskable`; PNGs at 2x |
| `icons` | `favicon.ico`, `favicon.svg`, `icon-16` to `icon-1024`, `apple-touch-icon-180`, `android-chrome-192`, `android-chrome-512`, `maskable-512` |
| `social` | `github-avatar-500` and `banner-1280x640` |
| `colors` | Color tokens (`tokens.css` or `<name>-tokens.css`, `tokens.json`), optionally a palette image |
| `scripts` | Optional: only scripts that rebuild the assets above |

Nothing else: no zip files, no previews, option sheets, guides, or review scripts, no license file (the repo's license covers the kit). Brand kit zips live only in `host39/.github` under `docs/brand`.

## Wording

- `docs/brand/README.md` describes only what the folder holds. No version or date lines ("v1.0, December 2026").
- No endorsement wording: never "a Host39 app", "a Host39 project", or "by Host39", and no endorsed lockup variants.
- "homelab" is one word, everywhere.

## Check

- The README renders the icon from `docs/brand/logo/svg/<name>-icon.svg` and the path exists.
- `git ls-files docs/brand` shows only the paths in the table above.
- `make lint` passes (markdownlint covers both READMEs).
