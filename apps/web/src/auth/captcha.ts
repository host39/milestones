import { authRoutes, emailCaptchaResponseSchema } from "@rsauth/contracts";
import { serverFetch } from "@web/api/browser";
import { AuthError, checked } from "@web/auth/api";

export async function solveCaptcha(signal: AbortSignal) {
  await import("altcha/external");
  const response = await checked(await serverFetch(authRoutes.emailCaptcha, { signal }));
  const challenge = emailCaptchaResponseSchema.parse(await response.json());
  signal.throwIfAborted();
  $altcha.algorithms.set(
    "PBKDF2/SHA-256",
    () => new Worker(new URL("altcha/workers/pbkdf2", import.meta.url), { type: "module" })
  );
  const controller = new AbortController();
  const abort = () => controller.abort(signal.reason);
  const widget = document.createElement("altcha-widget");
  widget.hidden = true;
  document.body.append(widget);
  signal.addEventListener("abort", abort, { once: true });
  try {
    // ALTCHA initializes its custom element in a microtask after connection.
    await Promise.resolve();
    signal.throwIfAborted();
    await widget.configure({
      challenge,
      auto: "off",
      display: "invisible",
      workers: 1,
    });
    const answer = await widget.verify({ controller });
    signal.throwIfAborted();
    if (answer?.payload) return answer.payload;
    throw new AuthError(400, "Couldn’t complete the email check. Try again.", "INVALID_CAPTCHA");
  } finally {
    signal.removeEventListener("abort", abort);
    widget.remove();
  }
}
