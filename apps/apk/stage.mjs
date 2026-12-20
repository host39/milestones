import { appendFileSync, cpSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Tauri generates the Android Studio project locally. Add our sources before Gradle
// collects the inputs to Java compilation, including on direct Android dev builds.
const main = join(import.meta.dirname, "gen/android/app/src/main");
const manifestPath = join(main, "AndroidManifest.xml");
const manifest = readFileSync(manifestPath, "utf8");
cpSync(join(import.meta.dirname, "src/android"), join(main, "java/app/milestones"), {
  recursive: true,
});

const gradle = join(main, "../../build.gradle.kts");
const appAuth = '    implementation("net.openid:appauth:0.11.1")';
if (!readFileSync(gradle, "utf8").includes(appAuth)) {
  appendFileSync(
    gradle,
    `
android {
    defaultConfig {
        manifestPlaceholders["appAuthRedirectScheme"] = "app.milestones"
    }
}

dependencies {
${appAuth}
}
`
  );
}

const receiver = 'android:name="app.milestones.OidcRedirectActivity"';
if (!manifest.includes(receiver)) {
  const end = "</application>";
  if (!manifest.includes(end)) throw new Error("Missing Android application manifest entry");
  writeFileSync(
    manifestPath,
    manifest.replace(
      end,
      `
        <activity android:name="net.openid.appauth.RedirectUriReceiverActivity"
            xmlns:tools="http://schemas.android.com/tools" tools:node="remove" />
        <activity ${receiver}
            android:exported="true" android:theme="@android:style/Theme.NoDisplay">
            <intent-filter>
                <action android:name="android.intent.action.VIEW" />
                <category android:name="android.intent.category.DEFAULT" />
                <category android:name="android.intent.category.BROWSABLE" />
                <data android:scheme="app.milestones" />
            </intent-filter>
        </activity>
    ${end}`
    )
  );
}
