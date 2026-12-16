import { updateProjectStatuses, type Workspace, workspace } from "@web/workspace/model";
import { sample } from "@web/workspace/sample";

const key = "milestones.workspace";

export function readWorkspace(): Workspace {
  try {
    const saved = localStorage.getItem(key);
    if (saved) {
      const parsed = workspace.safeParse(JSON.parse(saved));
      if (parsed.success) return updateProjectStatuses(parsed.data);
    }
  } catch {
    return sample;
  }
  return sample;
}

export function saveWorkspace(data: Workspace) {
  localStorage.setItem(key, JSON.stringify(data));
}
