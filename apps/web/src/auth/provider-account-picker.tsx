import {
  newProviderAccount,
  type ProviderMethod,
  providerAccounts,
} from "@web/auth/provider-account";
import { useState } from "react";

export function ProviderAccountPicker({ method }: { method: ProviderMethod }) {
  const [picked, setPicked] = useState("");
  const names = Object.keys(providerAccounts(method)).filter(Boolean);
  return (
    <>
      <label>
        {method === "forward" ? "Proxy Account on This Browser" : "Account on This Browser"}
        <select
          name="accountLabel"
          value={picked}
          onChange={(event) => setPicked(event.currentTarget.value)}
        >
          <option value="">Default Account</option>
          {names.map((name) => (
            <option key={name}>{name}</option>
          ))}
          <option value={newProviderAccount}>Add Another Account</option>
        </select>
      </label>
      {picked === newProviderAccount && (
        <label>
          New Account Name
          <input
            name="newAccountLabel"
            maxLength={32}
            pattern="[a-zA-Z0-9][a-zA-Z0-9 ]{0,31}"
            autoComplete="off"
            required
          />
        </label>
      )}
    </>
  );
}
