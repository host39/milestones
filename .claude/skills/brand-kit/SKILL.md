---
name: brand-kit
description: Map approved brand assets to the local docs/brand layout and README header.
---

# Brand Assets

Use the [DotMCP brand workflow](https://github.com/atb00ker/dotmcp/blob/main/development/skills/brand-kit-workflow/SKILL.md) for concept selection, project-specific conventions and handoff. Apply the following file layout when a kit is requested.

## Asset Locations

| Under `docs/brand/` | Contents |
| --- | --- |
| `README.md` | Files, quick use, icon sizes, colors, typography and usage |
| `logo/svg`, `logo/png` | Product-prefixed icon, light icon, lockup, wordmark, monochrome and white variants, favicon and maskable mark. Export PNGs at 2x. |
| `icons` | `favicon.ico`, `favicon.svg`, sizes 16 to 1024, Apple touch icon at 180, Android Chrome at 192 and 512, maskable at 512 |
| `social` | GitHub avatar at 500 and banner at 1280 × 640 |
| `colors` | CSS and JSON tokens, optionally a palette image |
| `scripts` | Reproducible asset generation when applicable |

## Verification

Use the approved product spelling. Check that the README icon resolves to the actual file under `docs/brand/logo/svg/`, badges point to existing resources and `git ls-files docs/brand` contains only intended assets. Run `pnpm check:markdown`.
