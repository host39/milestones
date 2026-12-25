import { type BrowserContext, test as base, type Page } from "@playwright/test";

const empty = { json: { items: [], total: 0 } };

/** Nobody shares anything with the account, and nobody said how anything is going. */
export async function unshared(target: BrowserContext | Page) {
  await target.route("**/web/api/v1/{invitations,notifications?*,status-updates}", (route) =>
    route.fulfill(empty)
  );
  await target.route("**/web/api/v1/shared", (route) =>
    route.fulfill({ json: { data: { goals: [], projects: [], unavailable: [] } } })
  );
}

/** Every page starts in a workspace nobody shares. A test replaces what it needs with `page.route`. */
export const test = base.extend({
  context: async ({ context }, use) => {
    await unshared(context);
    await context.route("**/web/api/v1/{goals,projects}/*/members", (route) =>
      route.fulfill(empty)
    );
    await use(context);
  },
});
