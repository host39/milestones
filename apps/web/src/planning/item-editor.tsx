import {
  createGoalRequestSchema,
  descriptionInputSchema,
  type GoalDto,
  type PatchGoalRequest,
  type PatchProjectRequest,
  type ProjectDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { deleteGoal, deleteProject, patchGoal, patchProject } from "@web/api/planning";
import { listMembers } from "@web/api/sharing";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { unauthorized } from "@web/planning/data";
import { colorValue } from "@web/planning/directory";
import { Modal } from "@web/workspace/controls";
import { colors } from "@web/workspace/model";
import { goalUrl } from "@web/workspace/navigation";
import { type FormEvent, useEffect, useRef, useState } from "react";

export type EditedItem = { kind: "Goal"; item: GoalDto } | { kind: "Project"; item: ProjectDto };
type Color = GoalDto["color"];

type Props = EditedItem & {
  goals: GoalDto[];
  owner: string;
  writeAccess: PlanningWriteAccess;
  close: () => void;
  /** The path to leave for after deleting the item on screen. */
  saved: (path?: string) => void;
  expire: () => void;
};

const palette: Color[] = [
  null,
  ...colors.map((hex): Color => {
    const value = Number.parseInt(hex.slice(1), 16);
    return [value >> 16, (value >> 8) & 255, value & 255];
  }),
];

const same = (left: unknown, right: unknown) => JSON.stringify(left) === JSON.stringify(right);

function changes<Item extends object>(item: Item, draft: Partial<Item>) {
  const entries = Object.entries(draft).filter(
    ([key, value]) => !same(value, item[key as keyof Item])
  );
  return entries.length ? (Object.fromEntries(entries) as Partial<Item>) : undefined;
}

function failure(error: unknown) {
  if (error instanceof ApiError && [404, 409, 412].includes(error.status))
    return { stale: true, message: "This item changed. Refresh before trying again." };
  if (error instanceof ApiError && [400, 422].includes(error.status))
    return { stale: false, message: "Check the details and try again." };
  return { stale: true, message: "Couldn’t confirm the change. Refresh before trying again." };
}

export function ItemEditor(props: Props) {
  const { kind, item, goals, owner, writeAccess, close, saved, expire } = props;
  const [sharedGoals, setSharedGoals] = useState<Set<string>>(new Set());
  const [sharing, setSharing] = useState<PatchProjectRequest>();
  const [color, setColor] = useState(item.color);
  const [state, setState] = useState<"ready" | "saving" | "confirming" | "stale">("ready");
  const [error, setError] = useState("");
  const pending = useRef<AbortController>(null);
  useEffect(() => () => pending.current?.abort(), []);
  useEffect(() => {
    if (kind !== "Project") return;
    const request = new AbortController();
    void Promise.all(
      goals.map(async ({ id }) => {
        try {
          const members = await listMembers(
            { kind: "goal", id },
            { owner, signal: request.signal }
          );
          return members.some((member) => member.role !== "owner") ? [id] : [];
        } catch {
          return [];
        }
      })
    ).then((matches) => {
      if (!request.signal.aborted) setSharedGoals(new Set(matches.flat()));
    });
    return () => request.abort();
  }, [goals, kind, owner]);
  const archived = props.kind === "Project" && props.item.archived;
  const disabled = state !== "ready" || Boolean(sharing || writeAccess.availability);

  async function run(
    operation: (signal: AbortSignal) => Promise<unknown>,
    path?: string,
    confirmSharing?: () => void
  ) {
    if (pending.current || !writeAccess.canWrite()) return;
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      await operation(request.signal);
      if (!request.signal.aborted) saved(path);
    } catch (reason) {
      if (request.signal.aborted) return;
      reportFailure(reason, confirmSharing);
    } finally {
      pending.current = null;
    }
  }

  function reportFailure(reason: unknown, confirmSharing?: () => void) {
    if (unauthorized(reason)) return expire();
    if (
      reason instanceof ApiError &&
      reason.code === "SHARING_CONFIRMATION_REQUIRED" &&
      confirmSharing
    ) {
      setState("ready");
      confirmSharing();
      return;
    }
    const { stale, message } = failure(reason);
    setState(stale ? "stale" : "ready");
    setError(message);
  }

  function save(draft: PatchGoalRequest & PatchProjectRequest) {
    if (
      draft.description !== undefined &&
      !descriptionInputSchema.safeParse(draft.description).success
    )
      return setError("Use at most 64 KiB of UTF-8 text and remove any null characters.");
    if (props.kind === "Goal") {
      const patch = changes<GoalDto>(props.item, draft);
      return patch ? run((signal) => patchGoal(props.item, patch, signal)) : close();
    }
    const patch = changes<ProjectDto>(props.item, draft);
    return patch
      ? run(
          (signal) => patchProject(props.item, patch, signal),
          undefined,
          () => setSharing(patch)
        )
      : close();
  }

  function confirmMove() {
    if (props.kind !== "Project" || !sharing) return;
    const project = props.item;
    const patch = { ...sharing, confirmSharing: true };
    setSharing(undefined);
    void run((signal) => patchProject(project, patch, signal));
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (disabled) return;
    const form = new FormData(event.currentTarget);
    const text = (name: string) => String(form.get(name) ?? "").trim();
    const title = text("title");
    if (!createGoalRequestSchema.shape.title.safeParse(title).success)
      return setError("Enter a name between 1 and 160 characters.");
    const description = text("description");
    // The textarea normalizes line endings. Preserve stored text when editing other fields.
    const descriptionChanged = description !== item.description.replace(/\r\n?/g, "\n").trim();
    const draft = { title, color, ...(descriptionChanged && { description }) };
    if (kind === "Goal") return void save(draft);
    const start = text("start") || null;
    const end = text("end") || null;
    if (start && end && start > end)
      return setError("The end date must be on or after the start date.");
    void save({ ...draft, start, end, goalId: text("goal") || null });
  }

  function remove() {
    if (props.kind === "Goal") return run((signal) => deleteGoal(props.item, signal), "/goals");
    const { goalId } = props.item;
    return run((signal) => deleteProject(props.item, signal), goalId ? goalUrl(goalId) : "/");
  }

  if (state === "confirming")
    return (
      <Modal title={`Delete ${kind}`} variant="small-dialog" close={() => setState("ready")}>
        <div className="dialog-form">
          <p>
            Delete {item.title}?{" "}
            {kind === "Goal"
              ? "Its projects stay, without a goal."
              : "Its tasks, views and files are deleted with it."}
          </p>
          <div className="form-actions">
            <button type="button" className="control" onClick={() => setState("ready")}>
              Cancel
            </button>
            <button type="button" className="danger" onClick={() => void remove()}>
              Delete {kind}
            </button>
          </div>
        </div>
      </Modal>
    );

  return (
    <Modal
      title={`Edit ${kind}`}
      variant="small-dialog"
      close={() => {
        if (state !== "saving") close();
      }}
    >
      <form className="dialog-form" onSubmit={submit}>
        <ConnectionStatus availability={writeAccess.availability} />
        <label>
          {kind} Name
          <input name="title" defaultValue={item.title} required disabled={disabled} />
        </label>
        <label>
          Description
          <textarea
            name="description"
            rows={3}
            defaultValue={item.description}
            disabled={disabled}
          />
        </label>
        {props.kind === "Project" && (
          <ProjectFields
            project={props.item}
            goals={goals}
            sharedGoals={sharedGoals}
            disabled={disabled}
          />
        )}
        <ColorField color={color} original={item.color} change={setColor} disabled={disabled} />
        {error && <p role="alert">{error}</p>}
        {sharing && (
          <div>
            <p role="alert">
              Moving this project gives more people access to its tasks, comments and files.
            </p>
            <div className="form-actions">
              <button type="button" className="control" onClick={() => setSharing(undefined)}>
                Cancel Move
              </button>
              <button
                type="button"
                className="primary"
                disabled={Boolean(writeAccess.availability)}
                onClick={confirmMove}
              >
                Confirm Move
              </button>
            </div>
          </div>
        )}
        <div className="form-actions item-actions">
          <button
            type="button"
            className="text-button danger-text"
            disabled={disabled}
            onClick={() => setState("confirming")}
          >
            Delete
          </button>
          {props.kind === "Project" && (
            <button
              type="button"
              className="control"
              disabled={disabled}
              onClick={() => void save({ archived: !archived })}
            >
              {archived ? "Restore" : "Archive"}
            </button>
          )}
          {state === "stale" ? (
            <button
              type="button"
              className="primary"
              disabled={Boolean(writeAccess.availability)}
              onClick={() => saved()}
            >
              Refresh
            </button>
          ) : (
            <button type="submit" className="primary" disabled={disabled}>
              {state === "saving" ? "Saving…" : "Save Changes"}
            </button>
          )}
        </div>
      </form>
    </Modal>
  );
}

function ProjectFields({
  project,
  goals,
  sharedGoals,
  disabled,
}: {
  project: ProjectDto;
  goals: GoalDto[];
  sharedGoals: Set<string>;
  disabled: boolean;
}) {
  return (
    <>
      <label>
        Goal
        <select name="goal" defaultValue={project.goalId ?? ""} disabled={disabled}>
          <option value="">No Goal</option>
          {goals.map(({ id, title }) => (
            <option key={id} value={id}>
              {title}
              {sharedGoals.has(id) ? " (Shared)" : ""}
            </option>
          ))}
        </select>
      </label>
      <div className="date-fields">
        <label>
          Start
          <input type="date" name="start" defaultValue={project.start ?? ""} disabled={disabled} />
        </label>
        <label>
          End
          <input type="date" name="end" defaultValue={project.end ?? ""} disabled={disabled} />
        </label>
      </div>
    </>
  );
}

function ColorField({
  color,
  original,
  change,
  disabled,
}: {
  color: Color;
  original: Color;
  change: (color: Color) => void;
  disabled: boolean;
}) {
  const names = ["No Color", "Teal", "Indigo", "Purple", "Amber"];
  const custom = palette.every((entry) => !same(entry, original));
  return (
    <fieldset className="color-field" disabled={disabled}>
      <legend>Color</legend>
      {(custom ? [...palette, original] : palette).map((entry, index) => (
        <input
          key={String(entry)}
          type="radio"
          name="color"
          aria-label={names[index] ?? "Current Color"}
          title={names[index] ?? "Current Color"}
          style={{ backgroundColor: colorValue(entry) }}
          checked={same(entry, color)}
          onChange={() => change(entry)}
        />
      ))}
    </fieldset>
  );
}
