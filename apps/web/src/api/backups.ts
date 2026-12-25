import type { BackupPreviewDto } from "@milestones/contracts";

export type Archive = { file: File; password?: string };
export class BackupError extends Error {}

export function checkRestore(result: BackupPreviewDto, preview: BackupPreviewDto) {
  const { replacementToken: _, transferToken: _transfer, ...counts } = preview;
  if (JSON.stringify(result) !== JSON.stringify(counts))
    throw new Error("Unexpected restore result");
}

/** Asks where the backup goes, while the click still allows that. A browser without that question
 * collects the backup in memory and puts it into its downloads. */
export async function chooseTarget(
  encrypted: boolean,
  kind: "backup" | "earlier-private" = "backup"
) {
  const suggestedName = `milestones-${kind}-${new Date().toISOString().slice(0, 10)}.zip${encrypted ? ".age" : ""}`;
  const browser: Window & {
    showSaveFilePicker?: (options: { suggestedName: string }) => Promise<FileSystemFileHandle>;
  } = window;
  const file = await browser.showSaveFilePicker?.({ suggestedName });
  async function save(content: ReadableStream<Uint8Array>, signal: AbortSignal) {
    if (file) return content.pipeTo(await file.createWritable(), { signal });
    const type = encrypted ? "application/octet-stream" : "application/zip";
    const blob = await new Response(content, { headers: { "Content-Type": type } }).blob();
    signal.throwIfAborted();
    const link = document.createElement("a");
    link.download = suggestedName;
    link.href = URL.createObjectURL(blob);
    setTimeout(() => URL.revokeObjectURL(link.href), 30_000);
    link.click();
  }
  return { save };
}
