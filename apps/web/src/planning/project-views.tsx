import type { PatchTaskRequest, ProjectDto, TaskDto } from "@milestones/contracts";
import type { usePlanning } from "@web/planning/data";
import { Tasks, taskStatus } from "@web/planning/lists";
import { ProjectBoard } from "@web/planning/project-board";
import type { TaskEdit } from "@web/planning/task-editor";
import { projectUrl } from "@web/workspace/navigation";
import { Roadmap } from "@web/workspace/roadmap";
import { Layers, List, SquareKanban } from "lucide-react";
import { NavLink, useMatch } from "react-router-dom";

type Props = {
  project: ProjectDto;
  tasks: TaskDto[];
  edit: (draft: TaskEdit) => void;
  changeTask: ReturnType<typeof usePlanning>["changeTask"];
  disabled: boolean;
};

function timelineRow(task: TaskDto) {
  return {
    id: task.id,
    title: task.title,
    status: taskStatus[task.status],
    start: task.start ?? "",
    due: task.end ?? "",
    task,
  };
}

type Row = ReturnType<typeof timelineRow>;

export function ProjectViews({ project, tasks, edit, changeTask, disabled }: Props) {
  const roadmap = useMatch("/projects/:projectId/roadmap");
  const board = useMatch("/projects/:projectId/board");
  const rows = roadmap ? tasks.map(timelineRow) : [];

  function open({ task }: Row) {
    if (!disabled && !project.archived) edit({ initial: task });
  }

  async function reschedule({ task, start, due }: Row) {
    const changes: PatchTaskRequest = {};
    if (start !== (task.start ?? "")) changes.start = start || null;
    if (due !== (task.end ?? "")) changes.end = due || null;
    if (!Object.keys(changes).length) return;
    const failed = await changeTask(task, changes);
    if (failed) edit(failed);
  }

  return (
    <>
      <nav className="view-tabs" aria-label="Views">
        <NavLink to={projectUrl(project.id)} end>
          <List size={14} /> Table
        </NavLink>
        <NavLink to={projectUrl(project.id, "board")} end>
          <SquareKanban size={14} /> Board
        </NavLink>
        <NavLink to={projectUrl(project.id, "roadmap")} end>
          <Layers size={14} /> Roadmap
        </NavLink>
      </nav>
      {roadmap ? (
        <Roadmap
          tasks={rows}
          allTasks={rows}
          disabled={project.archived}
          busy={disabled}
          open={open}
          dates={open}
          edit={reschedule}
        />
      ) : board ? (
        <ProjectBoard
          tasks={tasks}
          edit={edit}
          changeTask={changeTask}
          archived={project.archived}
          disabled={disabled}
        />
      ) : (
        <Tasks
          tasks={tasks}
          edit={project.archived ? undefined : (initial) => edit({ initial })}
          disabled={disabled}
        />
      )}
    </>
  );
}
