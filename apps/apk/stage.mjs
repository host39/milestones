import { cpSync, statSync } from "node:fs";
import { join } from "node:path";

// Tauri generates the Android Studio project locally. Add our sources before Gradle
// collects the inputs to Java compilation, including on direct Android dev builds.
const main = join(import.meta.dirname, "gen/android/app/src/main");
statSync(join(main, "AndroidManifest.xml"));
cpSync(join(import.meta.dirname, "src/android"), join(main, "java/app/milestones"), {
  recursive: true,
});
