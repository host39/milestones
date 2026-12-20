import { androidOidcCallback } from "@web/auth/oidc-paths";

function relay() {
  const { searchParams } = new URL(location.href);
  history.replaceState(null, "", androidOidcCallback);
  const destination = new URL("app.milestones:/oauth2redirect");
  if (searchParams.has("error")) return;
  for (const [name, maximum] of [
    ["code", 4096],
    ["state", 256],
    ["iss", 512],
  ] as const) {
    const values = searchParams.getAll(name);
    if (name === "iss" && !values.length) continue;
    const [value] = values;
    if (values.length !== 1 || !value || value.length > maximum || /[^\x21-\x7e]/.test(value)) {
      return;
    }
    destination.searchParams.set(name, value);
  }
  return destination.href;
}

const destination = relay();

export default function AndroidOidcCallback() {
  return (
    <main className="auth">
      <div className="auth-panel">
        <h1>Milestones sign-in</h1>
        {destination ? (
          <a className="primary" href={destination} rel="noreferrer">
            Return to Milestones
          </a>
        ) : (
          <p>Return to the Milestones app and try signing in again.</p>
        )}
      </div>
    </main>
  );
}
