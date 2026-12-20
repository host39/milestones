import type { ViewDto, ViewLayoutDto } from "@milestones/contracts";

export const viewIds = {
  table: "01994860-38b2-7123-8316-78234be12240",
  board: "01994860-38b2-7123-8316-78234be12241",
  roadmap: "01994860-38b2-7123-8316-78234be12242",
} satisfies Record<ViewLayoutDto, string>;

export function projectViews(projectId: string): ViewDto[] {
  const layouts = ["table", "board", "roadmap"] as const;
  const date = "2026-03-25T00:00:00Z";
  return layouts.map((layout, order) => ({
    id: viewIds[layout],
    layout,
    title: layout[0].toUpperCase() + layout.slice(1),
    projectId,
    boardColumnFieldId: null,
    boardSwimlane: "none",
    tableGrouping: "none",
    tableColumnWidths: {},
    tableColumns: [],
    roadmapStartFieldId: null,
    roadmapEndFieldId: null,
    filter: "",
    sort: [],
    visibleFieldIds: [],
    order,
    revision: "1",
    createdAt: date,
    updatedAt: date,
  }));
}
