import { z } from "zod";

export type ProviderMethod = "oidc" | "forward";

const names = z.record(z.string(), z.string());
export const newProviderAccount = "+";

function key(method: ProviderMethod) {
  return `milestones.provider-accounts:${method}`;
}

export function providerAccounts(method: ProviderMethod): Record<string, string> {
  try {
    return names.parse(JSON.parse(localStorage.getItem(key(method)) ?? "{}"));
  } catch {
    return {};
  }
}

export function providerAccountLabel(form: HTMLFormElement) {
  const values = new FormData(form);
  const name = values.get("accountLabel");
  return String(name === newProviderAccount ? values.get("newAccountLabel") : (name ?? ""))
    .trim()
    .toLowerCase();
}

/** A local label belongs to one account and is never sent to its provider. */
export function pinProviderAccount(method: ProviderMethod, name: string, owner: string) {
  const accounts = providerAccounts(method);
  if (Object.hasOwn(accounts, name)) return accounts[name] === owner;
  if (Object.values(accounts).includes(owner)) return false;
  try {
    localStorage.setItem(key(method), JSON.stringify({ ...accounts, [name]: owner }));
  } catch {
    // When storage is denied, the label remains local to this page.
  }
  return true;
}
