import { createHash } from "node:crypto";

/** What RSAuth expects of a sign-in at `origin`. */
export const bound = (origin: string, value: string) =>
  createHash("sha256").update(`${origin}\n${value}`).digest("base64url");
