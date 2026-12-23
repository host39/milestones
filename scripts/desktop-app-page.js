// Runs inside the desktop app's page (`scripts/check-desktop-app.mjs`).

const account = { displayName: "Casey Chen", username: "casey", password: "desktop app check" };
const project = "Desktop App Check";
const task = "Open the App Again";

async function report(body) {
  await fetch("/check/report", { method: "POST", body: JSON.stringify(body) });
}

async function find(what, search) {
  for (const end = Date.now() + 30_000; Date.now() < end; ) {
    const found = search();
    if (found) return found;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const text = document.body.textContent.slice(0, 600);
  throw new Error(`No ${what} at ${location.pathname}${location.hash}: ${text}`);
}

const shown = (element) => element.getClientRects().length > 0 && !element.disabled;
const name = (element) => (element.ariaLabel ?? element.textContent).trim();

const button = (label) =>
  find(`button ${label}`, () =>
    [...document.querySelectorAll("button, a")].find(
      (element) => shown(element) && name(element) === label
    )
  );
const text = (value) => find(`text ${value}`, () => document.body.textContent.includes(value));

/** React listens for the event, and reads the value past its own setter. */
async function fill(field, value) {
  const input = await find(`field ${field}`, () =>
    [...document.querySelectorAll(`input[name="${field}"]`)].find(shown)
  );
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function create(kind, title, opener) {
  (await button(opener)).click();
  await fill("title", title);
  (await button(`Create ${kind}`)).click();
  await text(title);
}

async function signIn() {
  await fill("username", account.username);
  await fill("password", account.password);
  (await button("Sign In")).click();
  await button("New");
}

/** Opens the project of the first step, as a link in the app does. */
async function openProject() {
  history.pushState(null, "", localStorage.getItem("check-project"));
  dispatchEvent(new PopStateEvent("popstate"));
  await text(project);
  await text(task);
}

const steps = {
  async "sign-in"(setupToken) {
    await fill("displayName", account.displayName);
    await fill("username", account.username);
    await fill("password", account.password);
    await fill("setupToken", setupToken);
    (await button("Create Administrator Account")).click();
    (await button("New")).click();
    await create("Project", project, "New Project");
    await create("Task", task, "Add Task");
    localStorage.setItem("check-project", location.href);
  },
  async "signed-in"() {
    await button("New");
    await openProject();
    window.open("/#second-window", "_blank", "noopener");
    const link = document.createElement("a");
    link.download = `milestones-check-${Date.now()}.txt`;
    link.href = URL.createObjectURL(new Blob(["Saved by the desktop app"]));
    link.click();
    await report({ name: "download", file: link.download });
    (await button(`${account.displayName} menu`)).click();
    (await button("Sign Out")).click();
    await button("Sign In");
  },
  async "signed-out"() {
    await button("Sign In");
    await signIn();
    await openProject();
  },
};

async function run({ step, token }) {
  if (location.hash === "#second-window") return report({ name: "second window" });
  try {
    await report({ name: "opened", visible: document.visibilityState === "visible" });
    await steps[step](token);
    await report({ name: "done" });
  } catch (error) {
    await report({ error: String(error) });
  }
}

run(document.currentScript.dataset);
