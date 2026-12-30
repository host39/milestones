export const passwordRecoveryPath = "/auth/recover";
export const passwordEnrollmentPath = "/auth/enroll";

type Landing = { token: string } | { invalid: true };
let landing: Landing | undefined;
let revision = 0;
const listeners = new Set<() => void>();

/** Run before the hash-based workspace router or any network activity. */
export function captureRecoveryLanding() {
  const { pathname, search, hash } = location;
  if (pathname !== passwordRecoveryPath && pathname !== passwordEnrollmentPath) return;
  if (!hash && !search) return;
  history.replaceState(null, "", pathname);
  const fragments = new URLSearchParams(hash.slice(1));
  const tokens = fragments.getAll("token");
  const token = tokens[0];
  const trusted = window.isSecureContext && !("__TAURI__" in globalThis);
  landing =
    trusted && !search && token && token.length <= 128 && fragments.size === 1
      ? { token }
      : { invalid: true };
  revision++;
  for (const listener of listeners) listener();
}

export function recoveryLandingRevision() {
  return revision;
}

export function subscribeRecoveryLanding(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function recoveryLanding() {
  return landing;
}

export function clearRecoveryLanding() {
  landing = undefined;
}
