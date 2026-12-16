import { makeView, type Project, type Task, type Workspace } from "@web/workspace/model";

const goals: Workspace["goals"] = [
  {
    id: "health",
    title: "Health",
    description: "Body and mind, for the long run.",
    color: "#0f766e",
  },
  {
    id: "homelab",
    title: "Homelab",
    description: "Servers, network and backups at home. Keep it quiet, cheap and recoverable.",
    color: "#4338ca",
  },
  { id: "learning", title: "Learning", description: "Languages and deep dives.", color: "#a21caf" },
  {
    id: "home",
    title: "Home",
    description: "Repairs and projects around the house.",
    color: "#b45309",
  },
];

function project(
  id: string,
  goal: string,
  title: string,
  description: string,
  status: Project["status"] = "In Progress"
): Project {
  return {
    id,
    goal,
    title,
    description,
    status,
    views: [
      makeView("Table", "plan", "Plan"),
      makeView("Board", "board"),
      makeView("Roadmap", "roadmap"),
    ],
  };
}

const projects = [
  project("marathon", "health", "Marathon Prep", "Build a steady base for spring."),
  project("knee", "health", "Knee Rehab", "Strength and mobility between runs."),
  project("sleep", "health", "Sleep Routine", "Keep a regular sleep schedule.", "Todo"),
  project("offsite", "homelab", "Offsite Backups", "Nightly encrypted copy to a second site."),
  project("rack", "homelab", "Rack Rebuild", "Shorter, quieter cables and labels."),
  project("network", "homelab", "Network VLANs", "Split IoT, guests and servers.", "Todo"),
  project(
    "proxy",
    "homelab",
    "Reverse Proxy and TLS",
    "One entry point with automatic TLS.",
    "Done"
  ),
  project("ups", "homelab", "UPS for the Rack", "Clean shutdown on power cuts.", "Done"),
  project(
    "photos",
    "homelab",
    "Self-Hosted Photo Library",
    "Move phone photos off the cloud.",
    "Todo"
  ),
  project(
    "monitoring",
    "homelab",
    "Solar Monitoring",
    "Track the inverter in Home Assistant.",
    "Todo"
  ),
  project("japanese", "learning", "Japanese N4", "Prepare for the N4 exam."),
  project("kitchen", "home", "Kitchen Refresh", "Finish the small updates before spring."),
];

function task(
  id: string,
  project: string,
  title: string,
  day: number,
  extras: Partial<Task> = {}
): Task {
  return {
    id,
    project,
    title,
    due: `2026-12-${String(day).padStart(2, "0")}`,
    start: "",
    status: "Todo",
    priority: "Medium",
    estimate: 1,
    iteration: "Sprint 4",
    labels: [],
    description: "",
    subtasks: [],
    dependencies: [],
    attachments: [],
    activity: [],
    ...extras,
  };
}

const tasks = [
  task("test-restore", "offsite", "Test Restore from Offsite Copy", 11, {
    start: "2026-12-09",
    priority: "Urgent",
    labels: ["Backup"],
    dependencies: ["order-drive"],
  }),
  task("order-drive", "offsite", "Order Second NAS Drive", 14, {
    start: "2026-12-10",
    status: "In Progress",
    priority: "High",
    estimate: 2,
    labels: ["Hardware", "Backup"],
    description:
      "Same model as the first drive so the pool can mirror. Check the warranty covers 24/7 use.",
    subtasks: [
      { id: "compare", title: "Compare Quotes", done: true },
      { id: "order", title: "Place Order", done: false },
    ],
    activity: [
      { id: "moved", text: "Moved to In Progress" },
      { id: "labels", text: "Added Hardware and Backup labels" },
    ],
  }),
  task("restic", "offsite", "Set Up Restic Repository", 18, {
    start: "2026-12-14",
    status: "In Progress",
    priority: "High",
    estimate: 3,
    labels: ["Backup"],
    subtasks: [
      { id: "repo", title: "Initialize Repository", done: true },
      { id: "keys", title: "Back Up Keys", done: false },
      { id: "check", title: "Check Repository", done: false },
    ],
  }),
  task("runbook", "offsite", "Write Restore Runbook", 23, {
    start: "2026-12-21",
    status: "In Progress",
    labels: ["Docs"],
  }),
  task("nightly", "offsite", "Schedule Nightly Job", 19, {
    start: "2026-12-14",
    labels: ["Backup"],
    dependencies: ["restic"],
  }),
  task("alerts", "offsite", "Alert on Failed Backup", 24, { labels: ["Alerts"] }),
  task("rotate", "offsite", "Rotate Repository Keys", 10, { status: "Done", labels: ["Security"] }),
  task("location", "offsite", "Pick the Offsite Location", 12, { status: "Done" }),
  task("drive-bays", "offsite", "Label the Drive Bays", 28, {
    status: "In Progress",
    priority: "Low",
    labels: ["Hardware"],
  }),
  task("smart", "offsite", "Check SMART Data Weekly", 29, { status: "In Progress" }),
  task("shelf", "rack", "Mount New Shelf", 4, { start: "2026-12-01", status: "Done" }),
  task("cables", "rack", "Run Cables", 16, { start: "2026-12-07", estimate: 2 }),
  task("ports", "rack", "Label Ports", 28, { priority: "Low" }),
  task("verify-tls", "proxy", "Verify TLS Renewal", 3, { status: "Done" }),
  task("test-shutdown", "ups", "Test Automatic Shutdown", 5, { status: "Done" }),
  task("long-run", "marathon", "Long Run, 18 km", 16),
  task("follow-up", "knee", "Book Physio Follow-Up", 16, { priority: "High" }),
  task("mobility", "knee", "Daily Mobility Routine", 28, { estimate: 2, labels: ["Habit"] }),
  task("balance", "knee", "Single-Leg Balance Test", 30),
  task("exercises", "japanese", "Finish Chapter 4 Exercises", 16),
  task("lesson", "japanese", "Lesson 12 · て-form", 17, { status: "In Progress" }),
  task("backsplash", "kitchen", "Pick Tiles for Backsplash", 17),
];

export const sample: Workspace = {
  goals,
  projects,
  tasks,
  home: ["Goals", "Tasks Due", "Projects"],
  ranges: { Goals: "All Dates", "Tasks Due": "This Week", Projects: "All Dates" },
  density: "Compact",
  theme: "System",
};
