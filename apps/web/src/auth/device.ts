// RSAuth counts wrong passwords from a known device on their own, so that a stranger cannot lock the
// account there. This is not a credential, and it stays after signing out.
const key = (server: string, username: string) =>
  `milestones.device:${server}:${username.trim().toLowerCase()}`;

export function deviceToken(server: string, username: string) {
  try {
    return localStorage.getItem(key(server, username)) ?? undefined;
  } catch {
    return;
  }
}

export function keepDevice(server: string, username: string, token?: string) {
  if (!token) return;
  try {
    localStorage.setItem(key(server, username), token);
  } catch {
    // Without storage, the next sign-in counts as one from a new device.
  }
}
