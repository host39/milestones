import { type CDPSession, expect, type Locator, test } from "@playwright/test";

test.use({ isMobile: true, hasTouch: true, viewport: { width: 390, height: 844 } });

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "isTauri", { value: true });
  });
  await page.clock.setFixedTime(new Date("2026-12-14T12:00:00Z"));
});

type Point = { x: number; y: number };

async function center(locator: Locator): Promise<Point> {
  const box = await locator.boundingBox();
  if (!box) throw new Error("Expected a visible touch control");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

async function touch(session: CDPSession, type: "touchStart" | "touchMove", point: Point) {
  await session.send("Input.dispatchTouchEvent", { type, touchPoints: [point] });
}

async function swipe(session: CDPSession, start: Point, end: Point) {
  await touch(session, "touchStart", start);
  for (let step = 1; step <= 8; step++) {
    await touch(session, "touchMove", {
      x: start.x + ((end.x - start.x) * step) / 8,
      y: start.y + ((end.y - start.y) * step) / 8,
    });
  }
  await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}

test("touch drags a Kanban card across the phone board and can still scroll the lane", async ({
  page,
  context,
}) => {
  await page.goto("/#/projects/offsite/board");
  const session = await context.newCDPSession(page);
  const todo = page.getByRole("region", { name: "Todo", exact: true });
  const active = page.getByRole("region", { name: "In Progress", exact: true });
  const grip = todo.getByRole("button", {
    name: "Move Test Restore from Offsite Copy",
    exact: true,
  });
  const board = page.locator(".board");
  const frame = await board.boundingBox();
  if (!frame) throw new Error("Expected a board on the phone");

  const source = await center(grip);
  await touch(session, "touchStart", source);
  await touch(session, "touchMove", { x: frame.x + frame.width - 10, y: source.y });
  await expect.poll(() => board.evaluate((element) => element.scrollLeft)).toBeGreaterThan(0);
  await touch(session, "touchMove", await center(active.getByRole("heading")));
  await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });

  const moved = active.getByRole("button", { name: /^Test Restore from Offsite Copy/ });
  await expect(moved).toBeInViewport();
  await expect(grip).toHaveCount(0);
  const before = await center(moved);
  await swipe(session, before, { x: before.x, y: before.y - 135 });
  await expect.poll(async () => (await center(moved)).y).toBeLessThan(before.y);
  await expect(page.getByRole("complementary", { name: "Task details" })).toHaveCount(0);

  await page.reload();
  await page.getByRole("link", { name: "Plan", exact: true }).tap();
  await page.getByRole("button", { name: /^Test Restore from Offsite Copy/ }).tap();
  const details = page.getByRole("complementary", { name: "Task details" });
  await expect(details.getByLabel("Status for Test Restore from Offsite Copy")).toHaveValue(
    "In Progress"
  );
});

test("touch scrolls the phone Roadmap, then moves and resizes a bar", async ({ page, context }) => {
  await page.goto("/#/projects/offsite/roadmap");
  const session = await context.newCDPSession(page);
  const timeline = page.locator(".timeline-scroll");
  const frame = await timeline.boundingBox();
  const track = await page.locator(".timeline-track").first().boundingBox();
  if (!frame || !track) throw new Error("Expected a Roadmap on the phone");
  const start = { x: frame.x + frame.width - 60, y: frame.y + 16 };
  await swipe(session, start, { x: frame.x + 20, y: start.y });
  await expect.poll(() => timeline.evaluate((element) => element.scrollLeft)).toBeGreaterThan(0);
  await expect
    .poll(() =>
      timeline.evaluate((element) => element.scrollWidth - element.clientWidth - element.scrollLeft)
    )
    .toBeLessThanOrEqual(1);

  const bar = page.getByRole("button", { name: /^Open Schedule Nightly Job/ });
  await expect(bar).toHaveAccessibleName(/14 Dec to 19 Dec/);
  await expect(bar).toBeInViewport();
  const dayWidth = track.width / 42;
  const source = await center(bar);
  await swipe(session, source, { x: source.x + 4 * dayWidth, y: source.y });
  await expect(bar).toHaveAccessibleName(/18 Dec to 23 Dec/);

  const due = page.getByRole("button", { name: "Change due date for Schedule Nightly Job" });
  const edge = await center(due);
  await swipe(session, edge, { x: edge.x + 2 * dayWidth, y: edge.y });
  await expect(bar).toHaveAccessibleName(/18 Dec to 25 Dec/);
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await page.reload();
  const plan = page.getByRole("link", { name: "Plan", exact: true });
  await plan.tap();
  await expect(plan).toHaveAttribute("aria-current", "page");
  await page
    .locator(".mobile-cards")
    .getByRole("button", { name: /^Schedule Nightly Job/ })
    .tap();
  const details = page.getByRole("complementary", { name: "Task details" });
  await expect(details.getByLabel("Start for Schedule Nightly Job")).toHaveValue("2026-12-18");
  await expect(details.getByLabel("Due for Schedule Nightly Job")).toHaveValue("2026-12-25");
});
