import type { Acknowledgement, Editable, Layout } from "@web/android/api";
import type { TaskSelection } from "@web/api/planning";
import { readTaskSelection } from "@web/planning/comparison";
import { useState } from "react";
import { matchPath, useLocation } from "react-router-dom";

export type Selection = {
  /** The address of this page. */
  url: string;
  home?: boolean;
  goals?: boolean;
  goal?: string;
  project?: string;
  picked?: TaskSelection;
  layout?: Layout;
  view?: string;
  offset: number;
  saved?: Acknowledgement;
  taskCheck?: Editable;
  revision?: string;
  notice?: string;
};

const layouts = ["table", "board", "roadmap"] as const satisfies Layout[];

export function layoutUrl(project: string, layout: Layout, view: string) {
  return `/projects/${project}/${layout}/${view}`;
}

function routeSelection(pathname: string, search: string): Selection {
  const scope = { url: pathname + search, offset: 0 };
  if (matchPath("/goals", pathname)) return { ...scope, goals: true };
  const goal = matchPath("/goals/:goal", pathname)?.params.goal;
  if (goal) return { ...scope, goal };
  const project = matchPath("/projects/:project", pathname)?.params.project;
  if (project) return { ...scope, project };
  const view = matchPath("/projects/:project/:layout/:view", pathname)?.params;
  const layout = layouts.find((item) => item === view?.layout);
  if (view?.project && view.view && layout)
    return { ...scope, project: view.project, layout, view: view.view };
  if (matchPath("/selection", pathname)) {
    const query = new URLSearchParams(search);
    return {
      ...scope,
      picked: readTaskSelection(query.get("goalIds"), query.get("projectIds")),
    };
  }
  return { ...scope, home: true };
}

/** What the address shows, with the page state that a new address drops. */
export function useSelection() {
  const { pathname, search } = useLocation();
  const [stored, setStored] = useState(() => routeSelection(pathname, search));
  let selection = stored;
  if (stored.url !== pathname + search) {
    selection = routeSelection(pathname, search);
    setStored(selection);
  }
  return [selection, setStored] as const;
}
