---
paths:
  - "**/*.md"
---

# Markdown Tables (Compact)

Use **compact** Markdown tables: short separator dashes and no column padding. This changes only alignment whitespace, never cell content (inline code, URLs, and so on). markdownlint enforces it (`MD060` with `"style": "compact"`).

## Rules

- **Separator row:** exactly three dashes per column, for example `| --- | --- |` for two columns. Never stretch dashes to match header or cell width.
- **Header and data rows:** one space after the opening `|` and before the closing `|` in each cell. Do **not** pad cells so pipes line up across rows.
- Keep the same number of columns on every row of a table.

## Examples

```markdown
<!-- BAD: padded columns, long separator dashes -->
| Crate               | Role              |
| ------------------- | ----------------- |
| `milestones-core`     | Domain layer      |

<!-- GOOD -->
| Crate | Role |
| --- | --- |
| `milestones-core` | Domain layer |
```
