import type { AppearanceSettings } from "@web/workspace/dialogs";
import { workspace } from "@web/workspace/model";
import { useEffect } from "react";

const key = "milestones.appearance";
const schema = workspace.pick({ theme: true, density: true }).strict();
const defaults: AppearanceSettings = { theme: "System", density: "Compact" };

export function readAppearance(): AppearanceSettings {
  try {
    const saved = localStorage.getItem(key);
    return saved === null ? defaults : schema.parse(JSON.parse(saved));
  } catch {
    return defaults;
  }
}

export function saveAppearance(appearance: AppearanceSettings) {
  try {
    localStorage.setItem(key, JSON.stringify(appearance));
  } catch {
    // The selected appearance still applies while this workspace is open.
  }
}

export function useAppearance({ theme, density }: AppearanceSettings) {
  useEffect(() => {
    const { dataset } = document.documentElement;
    dataset.theme = theme;
    dataset.density = density;
    return () => {
      delete dataset.theme;
      delete dataset.density;
    };
  }, [theme, density]);
}
