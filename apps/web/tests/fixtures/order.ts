import type {
  MoveTaskRequest,
  PatchTaskRequest,
  ProjectDto,
  TaskDto,
  ViewDto,
} from "@milestones/contracts";
import { expect, type Locator, type Page } from "@playwright/test";
import { projectViews, viewIds } from "./views";

const record = {
  revision: "12",
  createdAt: "2026-03-25T00:00:00Z",
  updatedAt: "2026-03-25T00:00:00Z",
};
export const signedInOwner = "01994860-38b2-7123-8316-78234be12230";
export const project: ProjectDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12232",
  goalId: null,
  title: "Lisbon",
  description: "",
  icon: "",
  color: null,
  readme: "",
  start: null,
  end: null,
  status: "open",
  archived: false,
};
export const task: TaskDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12233",
  projectId: project.id,
  parentTaskId: null,
  assignees: [],
  title: "Book train",
  description: "",
  status: "todo",
  priority: "medium",
  order: 0,
  start: null,
  end: null,
  estimate: null,
  trackedMinutes: null,
};
export const companion: TaskDto = {
  ...task,
  id: "01994860-38b2-7123-8316-78234be12234",
  title: "Find a guide",
  status: "inProgress",
};
export const finished: TaskDto = {
  ...task,
  id: "01994860-38b2-7123-8316-78234be12235",
  title: "Buy tickets",
  status: "done",
};
export const projectUrl = `/#/projects/${project.id}/views`;
const projectPath = `/web/api/v1/projects/${project.id}`;
export const viewsPath = `${projectPath}/views`;
export const initialRevision = "9007199254740993";

/** Wait for the unlocked device's directory before asserting on the rendered workspace. */
export async function openPlanning(page: Page, open: () => Promise<unknown>) {
  const reads = [
    { path: "/web/api/v1/goals", archived: false },
    { path: "/web/api/v1/projects", archived: false },
    { path: "/web/api/v1/projects", archived: true },
  ].map(({ path, archived }) =>
    page.waitForResponse(
      (response) => {
        const url = new URL(response.url());
        return (
          response.ok() &&
          response.request().headers()["x-milestones-ui-test-device"] === "1" &&
          url.pathname === path &&
          (url.searchParams.get("archived") === "true") === archived
        );
      },
      { timeout: 15000 }
    )
  );
  await Promise.all([...reads, open()]);
}

export async function setup(page: Page, layout: "board" | "table" = "board") {
  const viewId = viewIds[layout];
  const path = `${viewsPath}/${viewId}`;
  const others = layout === "table" ? [companion, finished] : [companion];
  const server = {
    task: { ...task },
    revision: initialRevision,
    orderedRevision: undefined as string | undefined,
    order: [task.id, ...others.map((item) => item.id)],
    archived: false,
    beforeTaskPage: Promise.resolve(),
    sort: [] as ViewDto["sort"],
    boardSwimlane: "none" as ViewDto["boardSwimlane"],
    tableGrouping: "none" as ViewDto["tableGrouping"],
    statusWrites: [] as { ifMatch: string; input: PatchTaskRequest }[],
    writes: [] as { ifMatch: string; input: MoveTaskRequest }[],
  };
  await page.route("**/web/api/auth/me", (route) =>
    route.fulfill({
      json: {
        data: {
          ...record,
          id: signedInOwner,
          username: "casey",
          displayName: "Casey Chen",
          role: "administrator",
          pending: false,
          disabled: false,
        },
      },
    })
  );
  await page.route("**/web/api/v1/goals?*", (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await page.route("**/web/api/v1/projects?*", (route) => {
    const archived = new URL(route.request().url()).searchParams.get("archived") === "true";
    const items = archived === server.archived ? [{ ...project, archived }] : [];
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(`${projectPath}/views/*/tasks?*`, async (route) => {
    const active = route.request().url().includes(`${path}/tasks?`);
    if (active) await server.beforeTaskPage;
    const initial = [server.task, ...others];
    const items = active
      ? server.order.map((id) => initial.find((item) => item.id === id))
      : initial;
    const revision = active ? (server.orderedRevision ?? server.revision) : "1";
    return route.fulfill({
      json: { items, total: items.length },
      headers: { "X-View-Revision": revision },
    });
  });
  await page.route(`${projectPath}/views?*`, (route) => {
    const items = projectViews(project.id).map((view) =>
      view.id === viewId
        ? {
            ...view,
            revision: server.revision,
            sort: server.sort,
            boardSwimlane: server.boardSwimlane,
            tableGrouping: server.tableGrouping,
          }
        : view
    );
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(
    (url) => url.pathname === `${viewsPath}/${viewIds.board}/wip-limits`,
    (route) => {
      expect(route.request().method()).toBe("GET");
      return route.fulfill({
        headers: { ETag: `"${layout === "board" ? server.revision : "1"}"` },
        json: { items: [], total: 0 },
      });
    }
  );
  await page.route(`${projectPath}/tasks/${task.id}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: PatchTaskRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    server.statusWrites.push({ ifMatch, input });
    if (ifMatch !== `"${server.task.revision}"`) return route.fulfill({ status: 412 });
    server.task = {
      ...server.task,
      status: input.status ?? server.task.status,
      priority: input.priority ?? server.task.priority,
      revision: (BigInt(server.task.revision) + 1n).toString(),
    };
    return route.fulfill({ json: { data: server.task } });
  });
  await page.route(`${path}/tasks/${task.id}/move`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: MoveTaskRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    server.writes.push({ ifMatch, input });
    if (ifMatch !== `"${server.revision}"` || input.taskRevision !== server.task.revision)
      return route.fulfill({ status: 412 });
    const next = server.order.filter((id) => id !== task.id);
    const index = input.nextId ? next.indexOf(input.nextId) : next.length;
    expect(index).toBeGreaterThanOrEqual(0);
    expect(input.previousId).toBe(next[index - 1] ?? null);
    next.splice(index, 0, task.id);
    server.order = next;
    server.revision = (BigInt(server.revision) + 1n).toString();
    server.task = {
      ...server.task,
      status: input.status ?? server.task.status,
      revision: input.status
        ? (BigInt(server.task.revision) + 1n).toString()
        : server.task.revision,
    };
    const view = projectViews(project.id).find((view) => view.id === viewId);
    return route.fulfill({
      headers: { ETag: `"${server.revision}"` },
      json: { data: { ...view, revision: server.revision, sort: server.sort } },
    });
  });
  return server;
}

export async function center(locator: Locator) {
  const box = await locator.boundingBox();
  if (!box) throw new Error("Expected a visible move control");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}
