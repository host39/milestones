import type { MemberDto } from "@milestones/contracts";
import { listMembers } from "@web/api/sharing";
import { isShared, memberNames } from "@web/planning/people";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { flushSync } from "react-dom";

const suggestionLimit = 5;
/** Matches how the server finds the people a text mentions. */
const mention = /(?<![\p{L}\p{N}_.+-])@(\w+)/gu;
const typing = /(?<![\p{L}\p{N}_.+-])@(\w*)$/u;

/** The people in a project, read once a text needs them. Mentions work without them. */
function useMembers(project: string, owner: string, needed: boolean) {
  const [members, setMembers] = useState<MemberDto[]>();
  useEffect(() => {
    if (!needed) return;
    const request = new AbortController();
    void listMembers({ kind: "project", id: project }, { owner, signal: request.signal }).then(
      (list) => {
        if (!request.signal.aborted) setMembers(list);
      },
      () => undefined
    );
    return () => request.abort();
  }, [needed, owner, project]);
  return isShared(members) ? members : undefined;
}

/** Links each `@username` of the project to that person's work. */
export function MentionText({
  text,
  project,
  owner,
}: {
  text: string;
  project: string;
  owner: string;
}) {
  const members = useMembers(project, owner, text.includes("@"));
  if (!members) return text;
  const people = new Map(members.map((member) => [member.username?.toLowerCase(), member]));
  const parts: ReactNode[] = [];
  let end = 0;
  for (const match of text.matchAll(mention)) {
    const person = people.get(match[1].toLowerCase());
    if (!person) continue;
    parts.push(
      text.slice(end, match.index),
      // A new tab keeps the open task and its unsaved changes.
      <a
        key={match.index}
        href={`#/selection?projectIds=${project}&mode=tasks&layout=people&person=${person.id}`}
        target="_blank"
        rel="noreferrer"
        title={person.name}
      >
        {match[0]}
      </a>
    );
    end = match.index + match[0].length;
  }
  return [...parts, text.slice(end)];
}

/** A text field that suggests the people in the project after an `@`. */
export function MentionField({
  label,
  value,
  change,
  rows,
  project,
  owner,
  disabled,
  required,
  className,
}: {
  label: string;
  value: string;
  change: (value: string) => void;
  rows: number;
  project: string;
  owner: string;
  disabled?: boolean;
  required?: boolean;
  className?: string;
}) {
  const id = useId();
  const field = useRef<HTMLTextAreaElement>(null);
  const [typed, setTyped] = useState<string>();
  const members = useMembers(project, owner, typed !== undefined);
  const names = memberNames(members);
  const start = typed?.toLowerCase() ?? "";
  const found =
    typed === undefined
      ? []
      : (members ?? [])
          .filter(
            ({ you, username, name }) =>
              !you &&
              username &&
              [username, name].some((text) => text.toLowerCase().startsWith(start))
          )
          .slice(0, suggestionLimit);

  function follow({ value, selectionStart }: HTMLTextAreaElement) {
    setTyped(typing.exec(value.slice(0, selectionStart))?.[1]);
  }

  function choose(username: string) {
    const input = field.current;
    if (!input || typed === undefined) return;
    const caret = input.selectionStart;
    const before = `${value.slice(0, caret - typed.length)}${username} `;
    // The new text has to be in the field before the caret moves, and before the next key.
    flushSync(() => {
      change(before + value.slice(caret));
      setTyped(undefined);
    });
    input.focus();
    input.setSelectionRange(before.length, before.length);
  }

  return (
    <div className={className ? `mention-field ${className}` : "mention-field"}>
      <label htmlFor={id}>{label}</label>
      <textarea
        ref={field}
        id={id}
        rows={rows}
        required={required}
        disabled={disabled}
        value={value}
        onChange={(event) => {
          change(event.currentTarget.value);
          follow(event.currentTarget);
        }}
        onSelect={(event) => follow(event.currentTarget)}
      />
      {found.length > 0 && !disabled && (
        <fieldset className="mention-options">
          <legend className="sr-only">Mention</legend>
          {found.map(({ id, username }) => (
            <button
              key={id}
              type="button"
              className="control"
              onClick={() => username && choose(username)}
            >
              {names.get(id)} <small>@{username}</small>
            </button>
          ))}
        </fieldset>
      )}
    </div>
  );
}
