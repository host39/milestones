import type { GoalDto, ProjectDto, ProjectProgressDto, SearchHitDto } from "@milestones/contracts";
import { readProgress } from "@web/planning/data";
import { planningProjectUrl } from "@web/planning/view-path";
import { useEffect, useState } from "react";

/** The in-memory directory used by navigation and search. */
export type HomeDirectory = {
  goals: Pick<GoalDto, "id" | "title" | "color">[];
  projects: Pick<ProjectDto, "id" | "title" | "goalId" | "status" | "archived">[];
};

export type ProgressMap = ReadonlyMap<string, ProjectProgressDto>;

export function colorValue(color?: [number, number, number] | null) {
  return color ? `rgb(${color.join(",")})` : undefined;
}

/** Progress only decorates the lists, so a failed read leaves them without it. */
export function useProgress(owner: string, projects: HomeDirectory["projects"] | undefined) {
  const [progress, setProgress] = useState<ProgressMap>();
  useEffect(() => {
    if (!projects?.length) return;
    const request = new AbortController();
    void readProgress(owner, request.signal).then(
      (rows) => {
        if (!request.signal.aborted) setProgress(rows);
      },
      () => {
        if (!request.signal.aborted) setProgress(undefined);
      }
    );
    return () => request.abort();
  }, [owner, projects]);
  return progress;
}

function projectDetail(
  status: HomeDirectory["projects"][number]["status"],
  row?: ProjectProgressDto
) {
  if (status === "open") return "Icebox";
  return row?.progress.total ? `${row.progress.done}/${row.progress.total}` : undefined;
}

export function treeItems({ goals, projects }: HomeDirectory, progress?: ProgressMap) {
  return {
    goals: goals.map(({ id, title, color }) => ({ id, title, color: colorValue(color) })),
    projects: projects
      .filter((item) => !item.archived)
      .map(({ id, title, goalId, status }) => ({
        id,
        title,
        goal: goalId,
        to: planningProjectUrl(id),
        detail: projectDetail(status, progress?.get(id)),
        completed: status === "completed",
      })),
  };
}

/** Says where a search result belongs, as far as the loaded directory knows. */
export function searchContext({ goals, projects }: HomeDirectory, progress?: ProgressMap) {
  const goalTitles = new Map(goals.map(({ id, title }) => [id, title]));
  const byId = new Map(projects.map((item) => [item.id, item]));
  return (hit: SearchHitDto) => {
    if (hit.kind === "goal") return;
    if (hit.kind === "task") return byId.get(hit.projectId)?.title;
    const project = byId.get(hit.id);
    if (!project) return;
    const detail = projectDetail(project.status, progress?.get(project.id));
    return [goalTitles.get(project.goalId ?? ""), detail].filter(Boolean).join(" · ");
  };
}
