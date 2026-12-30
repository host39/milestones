import { expect, type Route } from "@playwright/test";
import { draftTitle } from "@web/assistant/draft";
import { openPlanning, project, projectUrl, setup, task } from "./fixtures/order";
import { openAssistant } from "./fixtures/screen";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const provider = {
  provider: "openai-compatible",
  model: "milestone-model",
  destination: "https://assistant.example.com/v1",
};
const settingsPath = "**/web/api/v1/ai/provider";

test("the assistant is hidden when the operator leaves AI disabled", async ({ page }) => {
  await setup(page);
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: null } }));
  const response = page.waitForResponse((reply) => reply.url().endsWith("/v1/ai/provider"));
  await openPlanning(page, () => page.goto("/"));
  await response;
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Search" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Ask AI" })).toHaveCount(0);
});

test("the web assistant shows the destination and sends only the confirmed prompt", async ({
  page,
}) => {
  await setup(page);
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  const prompts: unknown[] = [];
  await page.route("**/web/api/v1/ai/chat", (route) => {
    prompts.push(route.request().postDataJSON());
    return route.fulfill({
      contentType: "text/event-stream",
      body: 'event: text\ndata: {"text":"Here is one idea."}\n\nevent: done\ndata: {}\n\n',
    });
  });
  const saved: { id: string; createdAt: string; prompt: string; reply: string }[] = [];
  await page.route("**/web/api/v1/ai/history", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { data: saved } });
    const input = route.request().postDataJSON();
    expect(input).toEqual({
      id: expect.any(String),
      prompt: "What should I plan first?",
      reply: "Here is one idea.",
    });
    saved.push({ ...input, createdAt: "2026-12-20T19:50:00Z" });
    return route.fulfill({ status: 204 });
  });
  await page.route("**/web/api/v1/ai/history/clear", (route) => {
    expect(route.request().method()).toBe("POST");
    saved.length = 0;
    return route.fulfill({ status: 204 });
  });
  await openPlanning(page, () => page.goto("/"));
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(
    dialog.getByText(/milestone-model at https:\/\/assistant\.example\.com\/v1/)
  ).toBeVisible();
  await dialog.getByLabel("Prompt").fill("What should I plan first?");
  expect(prompts).toEqual([]);
  await dialog.getByRole("button", { name: "Send Prompt" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Here is one idea.");
  expect(prompts).toEqual([
    {
      destination: provider.destination,
      model: provider.model,
      sendPrompt: true,
      prompt: "What should I plan first?",
    },
  ]);
  expect(saved).toHaveLength(0);
  await dialog.getByRole("button", { name: "Save Reply" }).click();
  await expect(dialog.getByRole("button", { name: "Reply Saved" })).toBeDisabled();
  await expect(dialog.locator("summary").getByText("What should I plan first?")).toBeVisible();
  expect(saved).toHaveLength(1);
  await dialog.getByRole("button", { name: "Clear History", exact: true }).click();
  expect(saved).toHaveLength(1);
  await dialog.getByRole("button", { name: "Confirm Clear History" }).click();
  await expect(dialog.getByText("No saved replies.")).toBeVisible();
  expect(saved).toHaveLength(0);
});

test("a project is shared only through Send With Project", async ({ page }) => {
  await setup(page, "table");
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  const projectId = projectUrl.split("/").at(-2);
  const sent: unknown[] = [];
  await page.route(`**/web/api/v1/ai/projects/${projectId}/chat`, async (route) => {
    expect(await route.request().headerValue("x-milestones-owner")).toBe(
      "01994860-38b2-7123-8316-78234be12230"
    );
    sent.push(route.request().postDataJSON());
    return route.fulfill({
      contentType: "text/event-stream",
      body: 'event: text\ndata: {"text":"Lisbon has open tasks."}\n\nevent: done\ndata: {}\n\n',
    });
  });
  await openPlanning(page, () => page.goto(`${projectUrl}/${viewIds.table}`));
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(
    dialog.getByText(/also shares Lisbon.*overdue open top-level task count/)
  ).toBeVisible();
  await dialog.getByLabel("Prompt").fill("Summarize the project.");
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send With Project" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText(
    "Lisbon has open tasks."
  );
  expect(sent).toEqual([
    {
      turn: {
        model: provider.model,
        destination: provider.destination,
        prompt: "Summarize the project.",
        sendPrompt: true,
      },
      sendProjectData: true,
    },
  ]);
});

test("a goal is shared only through Send With Goal", async ({ page }) => {
  await setup(page);
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12236",
    title: "Travel",
    description: "",
    icon: "",
    color: null,
    order: 0,
    revision: "1",
    createdAt: project.createdAt,
    updatedAt: project.updatedAt,
  };
  await page.route("**/web/api/v1/goals?*", (route) =>
    route.fulfill({ json: { items: [goal], total: 1 } })
  );
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  const sent: { path: string; input: unknown }[] = [];
  await page.route(/\/web\/api\/v1\/ai\/(goals\/[^/]+\/)?chat$/, answer);
  async function answer(route: Route) {
    sent.push({
      path: new URL(route.request().url()).pathname,
      input: route.request().postDataJSON(),
    });
    await route.fulfill({
      contentType: "text/event-stream",
      body: 'event: text\ndata: {"text":"Summary ready."}\n\nevent: done\ndata: {}\n\n',
    });
  }
  await openPlanning(page, () => page.goto(`/#/goals/${goal.id}`));
  await expect(page.getByRole("heading", { name: goal.title })).toBeVisible();
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(dialog.getByText(/also shares Travel’s title and counts/)).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Send With Project" })).toHaveCount(0);
  const prompt = "Summarize the goal.";
  const turn = {
    destination: provider.destination,
    model: provider.model,
    sendPrompt: true,
    prompt,
  };
  await dialog.getByLabel("Prompt").fill(prompt);
  await dialog.getByRole("button", { name: "Send Prompt" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
  expect(sent).toEqual([{ path: "/web/api/v1/ai/chat", input: turn }]);
  await dialog.getByRole("button", { name: "Send With Goal" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
  expect(sent[1]).toEqual({
    path: `/web/api/v1/ai/goals/${goal.id}/chat`,
    input: { turn, sendGoalData: true },
  });
});

test("Send With View shares the saved view even when a temporary filter is showing", async ({
  page,
}) => {
  await setup(page, "table");
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  const path = `/web/api/v1/ai/projects/${project.id}/views/${viewIds.table}/chat`;
  const sent: { search: string; input: unknown }[] = [];
  await page.route(
    (url) => url.pathname === path,
    (route) => {
      sent.push({
        search: new URL(route.request().url()).search,
        input: route.request().postDataJSON(),
      });
      return route.fulfill({
        contentType: "text/event-stream",
        body: 'event: text\ndata: {"text":"Summary ready."}\n\nevent: done\ndata: {}\n\n',
      });
    }
  );
  await openPlanning(page, () => page.goto(`${projectUrl}/${viewIds.table}?filter=status%3Adone`));
  await expect(page.getByRole("combobox", { name: "Filter tasks" })).toHaveValue("status:done");
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(
    dialog.getByText(
      /Table’s title, layout, and saved filter.*Temporary filters stay in Milestones/
    )
  ).toBeVisible();
  for (const name of ["Send Prompt", "Send With Project", "Draft Filter"]) {
    await expect(dialog.getByRole("button", { name, exact: true })).toBeVisible();
  }
  const prompt = "What is the saved view for?";
  await dialog.getByLabel("Prompt").fill(prompt);
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send With View" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
  expect(sent).toEqual([
    {
      search: "",
      input: {
        turn: {
          prompt,
          model: provider.model,
          destination: provider.destination,
          sendPrompt: true,
        },
        sendViewData: true,
      },
    },
  ]);
});

test("assistant task draft parser accepts one bounded title", () => {
  expect(draftTitle('{"title":"Book the train"}')).toBe("Book the train");
  for (const response of [
    "",
    "Book the train",
    'Here is a task: {"title":"Book the train"}',
    '{"title":"Book the train","projectId":"other"}',
    '{"title":"First\\nSecond"}',
    '{"title":" "}',
    JSON.stringify({ title: "é".repeat(161) }),
    JSON.stringify({ title: "a" }) + " ".repeat(1024),
  ]) {
    expect(draftTitle(response)).toBeUndefined();
  }
});

test("web assistant task draft waits for an edited, confirmed save", async ({ page }) => {
  await setup(page, "table");
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  await page.route("**/web/api/v1/ai/chat", (route) => {
    expect(route.request().postDataJSON().prompt).toContain("Return only a JSON object");
    const frame = JSON.stringify({ text: '{"title":"Draft itinerary"}' });
    return route.fulfill({
      contentType: "text/event-stream",
      body: `event: text\ndata: ${frame}\n\nevent: done\ndata: {}\n\n`,
    });
  });
  const tasks = `/web/api/v1/projects/${project.id}/tasks`;
  const writes: unknown[] = [];
  await page.route(`**/web/api/v1/projects/${project.id}`, (route) =>
    route.fulfill({ headers: { ETag: `"${project.revision}"` }, json: { data: project } })
  );
  await page.route(`**${tasks}`, (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["if-match"]).toBe(`"${project.revision}"`);
    const input = route.request().postDataJSON();
    writes.push(input);
    return route.fulfill({ status: 201, json: { data: { ...task, title: input.title } } });
  });
  await openPlanning(page, () => page.goto(`${projectUrl}/${viewIds.table}`));
  await openAssistant(page);
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  await assistant.getByLabel("Prompt").fill("Plan the next travel task");
  await assistant.getByRole("button", { name: "Draft Task Title" }).click();
  await assistant.getByRole("button", { name: "Review Task" }).click();
  const editor = page.getByRole("dialog", { name: "New Task" });
  await expect(editor.getByLabel("Task Name")).toHaveValue("Draft itinerary");
  expect(writes).toEqual([]);
  await editor.getByLabel("Task Name").fill("Review the itinerary");
  await editor.getByRole("button", { name: "Create Task" }).click();
  await expect(editor).toHaveCount(0);
  expect(writes).toEqual([{ title: "Review the itinerary" }]);
});

test("assistant filter draft is edited and explicitly applied to the current saved view", async ({
  page,
}) => {
  await setup(page, "table");
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  await page.route("**/web/api/v1/ai/chat", (route) => {
    const input = route.request().postDataJSON();
    expect(input).toEqual({
      model: provider.model,
      destination: provider.destination,
      sendPrompt: true,
      prompt: expect.stringContaining('{"query":"status:todo priority:high"}'),
    });
    const frame = JSON.stringify({ text: '{"query":"priority:high"}' });
    return route.fulfill({
      contentType: "text/event-stream",
      body: `event: text\ndata: ${frame}\n\nevent: done\ndata: {}\n\n`,
    });
  });
  const applied: string[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    const query = url.searchParams.get("filter");
    if (url.pathname.endsWith(`/views/${viewIds.table}/tasks`) && query) applied.push(query);
  });
  await openPlanning(page, () => page.goto(`${projectUrl}/${viewIds.table}`));
  await openAssistant(page);
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  await assistant.getByLabel("Prompt").fill("Show urgent or high priority tasks");
  await assistant.getByRole("button", { name: "Draft Filter", exact: true }).click();
  const draft = assistant.getByLabel("Draft Filter Query");
  await expect(draft).toHaveValue("priority:high");
  expect(applied).toEqual([]);
  await draft.fill("priority:urgent,high");
  await assistant.getByRole("button", { name: "Apply Draft Filter" }).click();
  await expect(assistant).toHaveCount(0);
  await expect(page.getByRole("combobox", { name: "Filter tasks" })).toHaveValue(
    "priority:urgent,high"
  );
  await expect.poll(() => applied).toContain("priority:urgent,high");
});

test("the web assistant docks on wide screens and restores focus when dismissed", async ({
  page,
}) => {
  await setup(page);
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  await page.setViewportSize({ width: 1280, height: 800 });
  await openPlanning(page, () => page.goto("/"));
  await openAssistant(page);
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  const bounds = await assistant.boundingBox();
  expect(bounds).not.toBeNull();
  expect((bounds?.x ?? 0) + (bounds?.width ?? 0)).toBe(1280);
  expect(bounds?.height).toBe(800);
  await expect(assistant.getByRole("button", { name: "Close Ask AI" })).toBeFocused();

  await page.setViewportSize({ width: 390, height: 780 });
  const narrow = await assistant.boundingBox();
  expect(narrow?.x).toBeGreaterThan(0);
  expect(narrow?.height).toBeLessThan(780);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.keyboard.press("Escape");
  await expect(assistant).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Search", exact: true })).toBeFocused();
});

test("a project exclusion persists and leaves plain prompts available", async ({ page }) => {
  await setup(page, "table");
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  let excluded = false;
  const writes: unknown[] = [];
  await page.route(`**/web/api/v1/ai/projects/${project.id}/privacy`, async (route) => {
    if (route.request().method() === "PUT") {
      expect(await route.request().headerValue("x-milestones-csrf")).toBeNull();
      const input = route.request().postDataJSON();
      writes.push(input);
      excluded = input.excluded;
    }
    return route.fulfill({ json: { data: { excluded } } });
  });
  const plain: unknown[] = [];
  await page.route("**/web/api/v1/ai/chat", (route) => {
    plain.push(route.request().postDataJSON());
    return route.fulfill({
      contentType: "text/event-stream",
      body: 'event: text\ndata: {"text":"One suggestion."}\n\nevent: done\ndata: {}\n\n',
    });
  });
  await openPlanning(page, () => page.goto(`${projectUrl}/${viewIds.table}`));
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await openAssistant(page);
  await dialog.getByRole("button", { name: "Exclude Project From Ask AI" }).click();
  await expect(dialog.getByText("This project is excluded from Ask AI.")).toBeVisible();
  expect(writes).toEqual([{ excluded: true }]);
  await page.reload();
  await openAssistant(page);
  await expect(dialog.getByRole("button", { name: "Allow Project in Ask AI" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Send With Project" })).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Send With View" })).toHaveCount(0);
  await dialog.getByLabel("Prompt").fill("What should I plan first?");
  await dialog.getByRole("button", { name: "Send Prompt" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("One suggestion.");
  expect(plain).toEqual([
    {
      destination: provider.destination,
      model: provider.model,
      sendPrompt: true,
      prompt: "What should I plan first?",
    },
  ]);
  await dialog.getByRole("button", { name: "Allow Project in Ask AI" }).click();
  await expect(dialog.getByRole("button", { name: "Send With Project" })).toBeVisible();
  expect(writes).toEqual([{ excluded: true }, { excluded: false }]);
});

test("Assistant task changes require consent, review and the existing revision-checked save", async ({
  page,
}) => {
  const server = await setup(page, "table");
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  let excluded = true;
  await page.route(`**/web/api/v1/ai/projects/${project.id}/privacy`, (route) =>
    route.fulfill({ json: { data: { excluded } } })
  );
  const turns: unknown[] = [];
  let answer: { status: string; priority: string; taskId?: string } = {
    status: "done",
    priority: "high",
    taskId: task.id,
  };
  await page.route(`**/web/api/v1/ai/projects/${project.id}/tasks/${task.id}/chat`, (route) => {
    turns.push(route.request().postDataJSON());
    return route.fulfill({
      contentType: "text/event-stream",
      body: `event: text\ndata: ${JSON.stringify({ text: JSON.stringify(answer) })}\n\nevent: done\ndata: {}\n\n`,
    });
  });

  await openPlanning(page, () => page.goto(`${projectUrl}/${viewIds.table}`));
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  const ask = editor.getByRole("button", { name: "Ask AI" });
  const save = editor.getByRole("button", { name: "Save Changes" });
  await expect(save).toBeDisabled();
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  const draft = assistant.getByRole("button", { name: "Draft Changes With Task" });
  await ask.click();
  await expect(assistant.getByText("This project is excluded from Ask AI.")).toBeVisible();
  await expect(draft).toHaveCount(0);
  expect(turns).toEqual([]);
  await assistant.getByRole("button", { name: "Close Ask AI" }).click();
  excluded = false;
  await ask.click();
  await expect(
    assistant.getByText(/Draft Changes With Task also share.*saved title, status/)
  ).toBeVisible();
  await assistant.getByLabel("Prompt").fill("Finish this task and raise its priority.");
  await draft.click();
  await expect(assistant.getByRole("alert")).toHaveText(
    "The assistant did not return a valid task change."
  );
  await expect(assistant.getByRole("button", { name: "Review Task Changes" })).toHaveCount(0);
  expect(server.statusWrites).toEqual([]);
  answer = { status: "done", priority: "high" };
  await draft.click();
  const proposal = assistant.getByRole("region", { name: "Task Change Draft" });
  await expect(proposal.getByText("Done", { exact: true })).toBeVisible();
  await expect(proposal.getByText("High", { exact: true })).toBeVisible();
  expect(turns).toEqual(
    Array(2).fill(
      expect.objectContaining({
        sendTaskData: true,
        turn: expect.objectContaining({
          sendPrompt: true,
          prompt: expect.stringContaining("Finish this task"),
        }),
      })
    )
  );
  expect(server.statusWrites).toEqual([]);
  await proposal.getByRole("button", { name: "Review Task Changes" }).click();
  await expect(assistant).toHaveCount(0);
  await expect(editor.getByRole("combobox", { name: "Status" })).toHaveValue("done");
  const priority = editor.getByRole("combobox", { name: "Priority" });
  await expect(priority).toHaveValue("high");
  await expect(editor.getByLabel("Task title")).toHaveValue(task.title);
  expect(server.statusWrites).toEqual([]);
  await priority.selectOption("urgent");
  server.task = { ...server.task, revision: "13" };
  await save.click();
  await expect(editor.getByRole("alert")).toHaveText(
    "The task changed. Refresh to review your edits."
  );
  expect(server.task.status).toBe(task.status);
  expect(server.statusWrites).toEqual([
    { ifMatch: `"${task.revision}"`, input: { status: "done", priority: "urgent" } },
  ]);
  await editor.getByRole("button", { name: "Refresh" }).click();
  await expect(editor.getByRole("status")).toContainText("Review your edits before saving.");
  await save.click();
  await expect(editor).toHaveCount(0);
  expect(server.statusWrites).toEqual([
    { ifMatch: `"${task.revision}"`, input: { status: "done", priority: "urgent" } },
    { ifMatch: '"13"', input: { status: "done", priority: "urgent" } },
  ]);
});

test("the assistant explains credential and model rejection using fixed messages", async ({
  page,
}) => {
  await setup(page);
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  let code = "PROVIDER_KEY_REJECTED";
  await page.route("**/web/api/v1/ai/chat", (route) =>
    route.fulfill({
      contentType: "text/event-stream",
      body: `event: error\ndata: ${JSON.stringify({ code })}\n\n`,
    })
  );
  await openPlanning(page, () => page.goto("/"));
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await dialog.getByLabel("Prompt").fill("Summarize.");
  const send = dialog.getByRole("button", { name: "Send Prompt" });
  await send.click();
  await expect(dialog.getByRole("alert")).toHaveText(/check the API key and its permissions/);
  code = "PROVIDER_MODEL_UNAVAILABLE";
  await send.click();
  await expect(dialog.getByRole("alert")).toHaveText(/check the model name, access, and base URL/);
  code = "private upstream failure details";
  await send.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The assistant could not complete the request. Try again."
  );
});

test("web assistant goal and project drafts go through editable create forms", async ({ page }) => {
  await setup(page);
  await page.route(settingsPath, (route) => route.fulfill({ json: { data: provider } }));
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12236",
    title: "Confirmed Goal",
    description: "",
    icon: "",
    color: null,
    order: 0,
    revision: "1",
    createdAt: project.createdAt,
    updatedAt: project.updatedAt,
  };
  const writes: unknown[] = [];
  let goalSaved = false;
  let invalidTitle = true;
  await page.route(
    (url) => url.pathname === "/web/api/v1/goals",
    (route) => {
      if (route.request().method() === "GET") {
        const items = goalSaved ? [goal] : [];
        return route.fulfill({ json: { items, total: items.length } });
      }
      expect(route.request().method()).toBe("POST");
      writes.push(route.request().postDataJSON());
      goalSaved = true;
      return route.fulfill({ status: 201, json: { data: goal } });
    }
  );
  await page.route("**/web/api/v1/projects", (route) => {
    expect(route.request().method()).toBe("POST");
    const input = route.request().postDataJSON();
    writes.push(input);
    return route.fulfill({
      status: 201,
      json: { data: { ...project, title: input.title, goalId: goal.id } },
    });
  });
  await page.route("**/web/api/v1/ai/chat", (route) => {
    const input = route.request().postDataJSON();
    const kind = input.prompt.includes("One goal title") ? "Goal" : "Project";
    expect(input).toEqual({
      model: provider.model,
      destination: provider.destination,
      sendPrompt: true,
      prompt: expect.stringContaining(`{"title":"One ${kind.toLowerCase()} title"}`),
    });
    const proposal = invalidTitle
      ? { title: `Draft ${kind}`, goalId: goal.id }
      : { title: `Draft ${kind}` };
    const frame = JSON.stringify({ text: JSON.stringify(proposal) });
    return route.fulfill({
      contentType: "text/event-stream",
      body: `event: text\ndata: ${frame}\n\nevent: done\ndata: {}\n\n`,
    });
  });

  await openPlanning(page, () => page.goto("/"));
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  await openAssistant(page);
  await assistant.getByLabel("Prompt").fill("Plan a travel goal.");
  const draftGoal = assistant.getByRole("button", { name: "Draft Goal Title" });
  await draftGoal.click();
  await expect(assistant.getByRole("alert")).toHaveText(
    "The assistant did not return a valid goal title."
  );
  await expect(assistant.getByRole("button", { name: "Review Goal" })).toHaveCount(0);
  invalidTitle = false;
  await draftGoal.click();
  await assistant.getByRole("button", { name: "Review Goal" }).click();
  const goalEditor = page.getByRole("dialog", { name: "New Goal" });
  await expect(goalEditor.getByLabel("Goal Name")).toHaveValue("Draft Goal");
  expect(writes).toEqual([]);
  await goalEditor.getByLabel("Goal Name").fill(goal.title);
  await goalEditor.getByRole("button", { name: "Create Goal" }).click();
  await expect(page.getByRole("heading", { name: goal.title })).toBeVisible();

  await openAssistant(page);
  await assistant.getByLabel("Prompt").fill("Plan a travel project.");
  await assistant.getByRole("button", { name: "Draft Project Title" }).click();
  await assistant.getByRole("button", { name: "Review Project" }).click();
  const projectEditor = page.getByRole("dialog", { name: "New Project" });
  await expect(projectEditor.getByLabel("Project Name")).toHaveValue("Draft Project");
  await expect(projectEditor.getByRole("combobox", { name: "Goal", exact: true })).toHaveValue(
    goal.id
  );
  expect(writes).toEqual([{ title: goal.title }]);
  await projectEditor.getByLabel("Project Name").fill("Confirmed Project");
  await projectEditor.getByRole("combobox", { name: "Initial View" }).selectOption("board");
  await projectEditor.getByRole("button", { name: "Create Project" }).click();
  await expect(projectEditor).toHaveCount(0);
  expect(writes).toEqual([
    { title: goal.title },
    { title: "Confirmed Project", goalId: goal.id, initialLayout: "board" },
  ]);
});
