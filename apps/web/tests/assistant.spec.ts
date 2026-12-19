import { expect, test } from "@playwright/test";
import { projectUrl, setup } from "./fixtures/order";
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
  await page.goto("/");
  await response;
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
  await page.goto("/");
  await page.getByRole("button", { name: "Ask AI" }).click();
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
  await page.goto(`${projectUrl}/${viewIds.table}`);
  await page.getByRole("button", { name: "Ask AI" }).click();
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(dialog.getByText(/also shares Lisbon/)).toBeVisible();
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
