import { lstatSync, realpathSync, symlinkSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const web = new URL("../../../apps/web/package.json", import.meta.url);
const resolve = createRequire(web).resolve;
const destination = join(dirname(resolve("@rsauth/vault/package.json")), "pkg");
const bindings = fileURLToPath(new URL("../pkg/rsauth", import.meta.url));

if (!lstatSync(destination, { throwIfNoEntry: false })) {
  realpathSync(join(bindings, "rsauth_vault_wasm.js"));
  symlinkSync(bindings, destination, "junction");
}
