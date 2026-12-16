export function planningProjectUrl(projectId: string) {
  return `/projects/${projectId}`;
}

export function planningViewUrl(projectId: string, viewId: string) {
  return `${planningProjectUrl(projectId)}/views/${viewId}`;
}
