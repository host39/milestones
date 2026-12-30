import { authRoutes, emailDeviceBodySchema } from "@rsauth/contracts";
import { serverFetch } from "@web/api/browser";

function storageKey(email: string) {
  return `milestones.email-device:${location.origin}:${email.trim().toLowerCase()}`;
}

function storedDevice(email: string) {
  try {
    const stored = localStorage.getItem(storageKey(email));
    if (stored) {
      const parsed = emailDeviceBodySchema.safeParse(JSON.parse(stored));
      if (parsed.success && Date.parse(parsed.data.data.expiresAt) > Date.now())
        return parsed.data.data;
    }
  } catch {
    // Recovery can still request mail as an unknown device.
  }
}

export function emailDevice(email: string) {
  return storedDevice(email)?.device;
}

export async function rememberEmailDevice(owner: string, email: string) {
  const stored = storedDevice(email);
  if (stored && Date.parse(stored.expiresAt) - Date.now() > 24 * 60 * 60 * 1000) return;
  try {
    const response = await serverFetch(authRoutes.emailDevice, { method: "POST", owner });
    if (!response.ok) return;
    const token = emailDeviceBodySchema.parse(await response.json());
    localStorage.setItem(storageKey(email), JSON.stringify(token));
  } catch {
    // Account verification does not depend on getting a mail allowance.
  }
}
