import { ranges, sections } from "@web/workspace/model";
import { useState } from "react";
import { z } from "zod";

export const projectScopes = ["In Progress", "Icebox", "Completed", "Archived", "All"] as const;

const key = "milestones.home";
const schema = z.strictObject({
  sections: z
    .array(z.enum(sections))
    .length(sections.length)
    .refine((items) => new Set(items).size === sections.length),
  due: z.enum(ranges),
  assigned: z.boolean(),
  projects: z.enum(projectScopes),
});
export type HomeSettings = z.infer<typeof schema>;

const defaults: HomeSettings = {
  sections: [...sections],
  due: "This Week",
  assigned: false,
  projects: "In Progress",
};

function read(): HomeSettings {
  try {
    const saved = localStorage.getItem(key);
    return saved === null ? defaults : schema.parse(JSON.parse(saved));
  } catch {
    return defaults;
  }
}

export function useHomeSettings() {
  const [settings, setSettings] = useState(read);
  function save(change: Partial<HomeSettings>) {
    const next = { ...settings, ...change };
    setSettings(next);
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      // The choice still applies while Home is open.
    }
  }
  return { settings, save };
}
