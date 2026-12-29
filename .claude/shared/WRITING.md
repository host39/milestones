# Voice and Writing Conventions

## Writing Style

- Never use em-dashes.
- Do not use announcement colons, meaning a lead-in phrase followed by a colon that then introduces the point.
- Labels of a form or template, such as "Goal:", are fine.
- "homelab" is always one word, everywhere.

## Voice Input

- The user dictates with speech-to-text models, which often get words wrong.
- Correct likely mistakes using the surrounding context.
- If something still does not make sense, ask instead of guessing.

## Names of Files

- A Markdown file has one word in capital letters as its name, such as `WRITING.md`, `README.md` and `SKILL.md`.
- Decision records are the exception. They are called `docs/adr/001-short-title.md`.
- Files that a tool finds by a fixed name or path keep it, such as those in `.claude/rules/` and `.github/`.
- A skill has a lowercase folder with hyphens, and a `SKILL.md` with a name and a description of when to use it.
- Rename an existing file only together with every link and path filter that names it.
