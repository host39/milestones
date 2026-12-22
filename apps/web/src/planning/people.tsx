import { assigneeLimit, type MemberDto, type TaskDto } from "@milestones/contracts";
import { listMembers, setAssignees } from "@web/api/sharing";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { initials } from "@web/workspace/controls";
import { useCallback } from "react";
import { Link } from "react-router-dom";

export type MemberNames = ReadonlyMap<string, string>;

/** Everyone who joined. People with the same name are told apart by their username. */
export function memberNames(members: MemberDto[] = []): MemberNames {
  const joined = members.filter((member) => member.joined);
  const count = new Map<string, number>();
  for (const { name } of joined) count.set(name, (count.get(name) ?? 0) + 1);
  return new Map(
    joined.map(({ id, name, username }) => [
      id,
      count.get(name) === 1 ? name : `${name} (${username})`,
    ])
  );
}

/** Everything about people stays hidden until someone else joined. */
export function isShared(members: MemberDto[] = []) {
  return members.filter((member) => member.joined).length > 1;
}

const nobody = "Unassigned";

/** Stands for nobody where a person is chosen by account ID. */
export const unassigned = "none";

/** The filter clause that finds each person's tasks, with its name in menus. */
export function peopleFilters(members: MemberDto[] = []) {
  const names = memberNames(members);
  const people = members.flatMap(({ id, username, you }) => {
    const name = names.get(id);
    if (you) return [["assignee:@me", "Me"] as const];
    if (!name || !username) return [];
    return [[`assignee:${/[\s,]/.test(username) ? `"${username}"` : username}`, name] as const];
  });
  return [...people, ["no:assignee", nobody] as const];
}

/** One group for each person and one for work nobody has. A task is in the group of everyone on it. */
export function peopleGroups(names: MemberNames) {
  return {
    field: "Assignee",
    labels: [...names.values(), nobody],
    of(task: TaskDto) {
      const people = task.assignees.flatMap((id) => names.get(id) ?? []);
      return people.length ? people : [nobody];
    },
  };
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

/** Opens who works on what in a goal or project. Hidden until someone else joined. */
export function WorkloadLink({
  item: { kind, id },
  owner,
  refreshed,
  expire,
}: {
  item: { kind: "goal" | "project"; id: string };
  owner: string;
  /** Changes whenever the page reads the workspace again. */
  refreshed: unknown;
  expire: () => void;
}) {
  // biome-ignore lint/correctness/useExhaustiveDependencies: a refresh reads the people again
  const read = useCallback(
    (signal: AbortSignal) => listMembers({ kind, id }, { owner, signal }),
    [kind, id, owner, refreshed]
  );
  const { data } = useSection(read, expire);
  if (!data || data === "failed" || !isShared(data)) return null;
  return (
    <Link className="control" to={`/selection?${kind}Ids=${id}&mode=tasks&layout=people`}>
      Workload
    </Link>
  );
}
