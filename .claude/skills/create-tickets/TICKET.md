# Ticket

One ticket holds one decision, fix or outcome. Every skill that files issues uses this format. Leave out a part that has nothing to say, except "Goal" and "Done When".

The title says what is wrong or what to do, in plain words and without a number or a prefix.

```markdown
<One line. For new work, the size (S, M or L) and the part of the product. For a finding, the severity in bold and how it was confirmed.>

<!-- Only with the human-blocked label -->
> A person removes the `human-blocked` label before an AI starts this.

## Goal

<How it should be, in one or two sentences.>

## Why

<The need or the harm. Link the section of the idea, architecture or roadmap, and code at a fixed commit.>

## Steps

- [ ] <Three to eight concrete steps, also for the documents to correct>

## Done When

- <A test, CI job or command that proves it>

## Out of Scope

- <What another ticket covers, with its number>

## Depends On

- #<number>, or "Nothing"
```

S is up to about 150 changed lines without tests, M up to about 500, and L is above that.

- Do not repeat what a linked document says. Link the exact section. While the repository has no commit, name the path instead.
- Name fixes that look right but break honest use.
- Put small points with the same cause into one ticket, with a table of the places.
- Some tools break links of more than about 140 characters, so shorten the commit in those.
- Give the labels to the tool that files the issue. A draft names them in a comment on its first line.
- Write the issues as local drafts first and check links, line numbers and private words with a script. After filing, read each one back and compare it with its draft.
