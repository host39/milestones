# Host39 Brand Files

Use the [brand kit workflow](../skills/brand-kit-workflow/SKILL.md) for design and approval. Use the established product spellings, including Milestones, Taskies, Fairshare, Headquarter, beats and wikilab. Check the target for the current spelling and case.

Keep marks free of endorsement wording and endorsed lockups. Hand the approved kit to the Home39 project when authorized.

## Repository Layout

Keep only the final kit and its supporting files under `docs/brand/`.

```text
docs/brand/
  README.md
  colors/
  icons/
  logo/
  social/
  scripts/
```

Include `scripts/` only when it rebuilds the assets. The README describes the contents without version or date lines. Keep samples, options and guides outside the kit. Store zip archives for Host39 products in `host39/.github` under `docs/brand/`, for example `taskies-brand-kit.zip`. Check ownership before publishing assets for transferred projects.

## README Header

Follow the [Rust template example](https://github.com/atb00ker/template-rust-init). Center the icon, project title and badges, then give the description.

```html
<!-- markdownlint-disable MD033 MD041 -->

<div align="center">

<img src="docs/brand/logo/svg/<name>-icon.svg" width="88" height="88" alt="" />

# Project Title

[badges]

</div>

Description.
```
