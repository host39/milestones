import { assigneeLimit, type MemberDto, type TaskDto } from "@milestones/contracts";
import { listMembers, setAssignees } from "@web/api/sharing";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { initials } from "@web/workspace/controls";
import { useCallback } from "react";

export type MemberNames = ReadonlyMap<string, string>;

export function memberNames(members: MemberDto[] | undefined): MemberNames {
  return new Map(members?.map(({ id, name }) => [id, name]));
}

/** Who works on a task, for its row or card. */
export function Assignees({ task, names }: { task: TaskDto; names: MemberNames }) {
  const people = task.assignees.flatMap((id) => {
    const name = names.get(id);
    return name ? [{ id, name }] : [];
  });
  if (!people.length) return null;
  const list = people.map(({ name }) => name).join(", ");
  return (
    <span className="assignees" title={list}>
      <span className="sr-only">Assigned to {list}</span>
      {people.slice(0, 3).map(({ id, name }) => (
        <span key={id} className="avatar" aria-hidden>
          {initials(name)}
        </span>
      ))}
      {people.length > 3 && <small aria-hidden>+{people.length - 3}</small>}
    </span>
  );
}

/** Chooses who works on a task. Hidden while nobody else is in its project. */
export function AssigneePicker({
  task,
  owner,
  locked,
  expire,
  begin,
  finish,
}: {
  task: TaskDto;
  owner: string;
  locked: boolean;
  expire: () => void;
  begin: (request: AbortController) => boolean;
  finish: (request: AbortController, result: { task: TaskDto } | { error: unknown }) => void;
}) {
  const { projectId } = task;
  const read = useCallback(
    (signal: AbortSignal) => listMembers({ kind: "project", id: projectId }, { owner, signal }),
    [projectId, owner]
  );
  const { data, retry } = useSection(read, expire);
  if (data === "failed")
    return (
      <div className="dialog-form">
        <SectionStatus data={data} name="people" retry={retry} />
      </div>
    );
  const people = data?.filter((member) => member.joined) ?? [];
  if (people.length < 2) return null;

  async function save(accountIds: string[]) {
    const request = new AbortController();
    if (!begin(request)) return;
    try {
      const saved = await setAssignees(task, accountIds, { owner, signal: request.signal });
      finish(request, { task: saved });
    } catch (error) {
      finish(request, { error });
    }
  }

  return (
    <fieldset className="dialog-form assignee-picker" disabled={locked}>
      <legend>Assignees</legend>
      {people.map(({ id, name, you }) => {
        const assigned = task.assignees.includes(id);
        return (
          <label key={id}>
            <input
              type="checkbox"
              checked={assigned}
              disabled={!assigned && task.assignees.length >= assigneeLimit}
              onChange={() =>
                void save(
                  assigned
                    ? task.assignees.filter((other) => other !== id)
                    : [...task.assignees, id]
                )
              }
            />
            <span dir="auto">{name}</span>
            {you && <small>You</small>}
          </label>
        );
      })}
    </fieldset>
  );
}
