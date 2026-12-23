/** Whether this page, bundled or from a server, runs in the iOS app (`apps/ipa/src/hosted.rs`). */
export const iosApp = "__MILESTONES_IOS__" in globalThis;

/** The app answers this address with its own page, which asks for a server. */
export function changeServer() {
  globalThis.location.assign("milestones:change-server");
}
