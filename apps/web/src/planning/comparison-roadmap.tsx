import type { DependencyDto, ProjectDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { addProjectDependency, removeDependency } from "@web/api/planning";
import { readDependencies, type SharedAccess, unauthorized } from "@web/planning/data";
import { projectStatus } from "@web/planning/lists";
import { planningProjectUrl } from "@web/planning/view-path";
import { Roadmap } from "@web/workspace/roadmap";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

type Props = {
  projects: ProjectDto[];
  titles: ReadonlyMap<string, string>;
  group: boolean;
  shared?: SharedAccess;
  owner: string;
  disabled: boolean;
  canWrite: () => boolean;
  expire: () => void;
};

function changeError(error: unknown) {
  return error instanceof ApiError && error.status === 409
    ? "That dependency conflicts with the current project schedule."
    : "Couldn’t confirm the dependency change. Review the current links.";
}

export function ProjectComparisonRoadmap({
  projects,
  titles,
  group,
  shared,
  owner,
  disabled,
  canWrite,
  expire,
}: Props) {
  const [loaded, setLoaded] = useState<{ revision: number; items: DependencyDto[] }>();
  const [revision, refresh] = useState(0);
  const [blocker, setBlocker] = useState("");
  const [blocked, setBlocked] = useState("");
  const [failed, setFailed] = useState(false);
  const [saving, setSaving] = useState(false);
  // Only the owner links projects, and only their own.
  const own = projects.filter(({ id }) => !shared?.has(id));
  const available = own.length > 1;
  const [notice, setNotice] = useState("");
  const write = useRef<AbortController>(null);
  useEffect(() => () => write.current?.abort(), []);
  useEffect(() => {
    if (!available) return;
    const read = new AbortController();
    void readDependencies(owner, read.signal).then(
      (result) => {
        if (!read.signal.aborted) {
          setLoaded({ revision, items: result });
          setFailed(false);
        }
      },
      (error: unknown) => {
        if (read.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setFailed(true);
      }
    );
    return () => read.abort();
  }, [available, owner, expire, revision]);

  const edges = loaded?.revision === revision ? loaded.items : undefined;

  const byId = new Map(projects.map((project) => [project.id, project]));
  const visible = (edges ?? []).filter(
    ({ blocker, blocked }) =>
      blocker.kind === "project" &&
      blocked.kind === "project" &&
      byId.has(blocker.id) &&
      byId.has(blocked.id)
  );
  const predecessors = new Map<string, string[]>();
  for (const edge of visible) {
    const group = predecessors.get(edge.blocked.id);
    if (group) group.push(edge.blocker.id);
    else predecessors.set(edge.blocked.id, [edge.blocker.id]);
  }
  const goalName = (project: ProjectDto) =>
    (project.goalId && titles.get(project.goalId)) || "No Goal";
  const ordered = group
    ? [...projects].sort((a, b) => goalName(a).localeCompare(goalName(b)))
    : projects;
  const choices = ordered.filter(({ id }) => !shared?.has(id));
  const rows = ordered.map((project) => ({
    id: project.id,
    title: project.title,
    status: projectStatus[project.status],
    start: project.start ?? "",
    due: project.end ?? "",
    dependencies: predecessors.get(project.id),
    project,
  }));
  const ready = Boolean(edges) && !disabled && !failed && !saving;
  const valid =
    blocker !== blocked &&
    byId.has(blocker) &&
    byId.has(blocked) &&
    !visible.some((edge) => edge.blocker.id === blocker && edge.blocked.id === blocked);

  async function change(edge?: DependencyDto) {
    if (!ready || write.current || !canWrite() || (!edge && !valid)) return;
    const request = new AbortController();
    write.current = request;
    setSaving(true);
    setNotice("");
    try {
      if (edge) {
        await removeDependency(edge, request.signal, owner);
        setLoaded(
          (current) =>
            current && { ...current, items: current.items.filter((item) => item.id !== edge.id) }
        );
      } else {
        const created = await addProjectDependency(blocker, blocked, owner, request.signal);
        setLoaded((current) => current && { ...current, items: [...current.items, created] });
        setBlocker("");
        setBlocked("");
      }
    } catch (error) {
      if (request.signal.aborted) return;
      if (unauthorized(error)) expire();
      else setNotice(changeError(error));
      refresh((number) => number + 1);
    } finally {
      write.current = null;
      if (!request.signal.aborted) setSaving(false);
    }
  }

  return (
    <>
      <Roadmap
        tasks={rows}
        allTasks={rows}
        itemLabel="Project"
        printTitle="Project Roadmap"
        disabled
        label={({ project }) => (
          <div className="comparison-task">
            <Link to={planningProjectUrl(project.id)}>{project.title}</Link>
            {group && <small className="comparison-project">{goalName(project)}</small>}
          </div>
        )}
      />
      {failed && <p role="alert">Couldn’t load project dependencies.</p>}
      {available && (
        <details className="view-summary">
          <summary>Project Dependencies</summary>
          <form
            className="view-summary-controls"
            onSubmit={(event) => {
              event.preventDefault();
              void change();
            }}
          >
            <label>
              Predecessor
              <select
                value={blocker}
                disabled={!ready}
                onChange={(event) => setBlocker(event.target.value)}
              >
                <option value="">Choose Project</option>
                {choices.map(({ id, title }) => (
                  <option key={id} value={id}>
                    {title}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Dependent
              <select
                value={blocked}
                disabled={!ready}
                onChange={(event) => setBlocked(event.target.value)}
              >
                <option value="">Choose Project</option>
                {choices.map(({ id, title }) => (
                  <option key={id} value={id}>
                    {title}
                  </option>
                ))}
              </select>
            </label>
            <button type="submit" className="control" disabled={!ready || !valid}>
              Add Dependency
            </button>
          </form>
          {visible.map((edge) => (
            <p key={edge.id}>
              {byId.get(edge.blocked.id)?.title} depends on {byId.get(edge.blocker.id)?.title}{" "}
              <button
                type="button"
                className="control"
                disabled={!ready}
                onClick={() => void change(edge)}
              >
                Remove Dependency
              </button>
            </p>
          ))}
          {notice && <p role="status">{notice}</p>}
        </details>
      )}
    </>
  );
}
