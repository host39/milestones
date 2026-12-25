import {
  type BackupDto,
  type BackupPreviewDto,
  backupPasswordRequestSchema,
  backupPreviewSchema,
  backupSchema,
  detailsResponseSchema,
  type ExportRequest,
  exportRequestSchema,
} from "@milestones/contracts";
import { type BrowserOptions, browserFetch } from "@web/api/browser";
import { readError } from "@web/api/errors";

const root = "/v1/backups";
const job = detailsResponseSchema(backupSchema);
const current = detailsResponseSchema(backupSchema.nullable());
const summary = detailsResponseSchema(backupPreviewSchema);
const mib = 1024 * 1024;
const memoryLimit = 64 * mib;
const transferTimeout = 330_000;
const failures = new Map([
  [
    "files",
    "This backup includes more than 256 attachments. Export without attachments or select fewer projects.",
  ],
  ["records", "This backup includes more than 100,000 records. Select fewer projects."],
  [
    "metadata",
    "This backup exceeds the planning or attachment metadata limits. Select fewer projects.",
  ],
  ["archive", "This backup exceeds 1 GiB. Export without attachments or select fewer projects."],
  ["restore", "The server couldn’t verify that this backup can be imported."],
]);

type Request = { owner: string; signal: AbortSignal };
export type Archive = { file: File; password?: string };
export class BackupError extends Error {}

async function request(path: string, options: BrowserOptions & Request, status = 200) {
  options.signal.throwIfAborted();
  const response = await browserFetch(root + path, options);
  if (response.ok && response.status !== status) throw new Error("Unexpected backup response");
  if (response.ok && path.endsWith("/download")) return response;
  // Metadata and error envelopes are small, even for a gigabyte archive.
  const limited = response.body
    ? new Response(response.body.pipeThrough(checkSize(0, 64 * 1024)), response)
    : response;
  if (!limited.ok) throw await readError(limited);
  return limited;
}

function wait(signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    signal.throwIfAborted();
    function abort() {
      clearTimeout(timer);
      reject(signal.reason);
    }
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", abort);
      resolve();
    }, 2000);
    signal.addEventListener("abort", abort, { once: true });
  });
}

export async function prepareBackup(options: Request, selection: ExportRequest) {
  const body = exportRequestSchema.parse(selection);
  const started = await request("", { ...options, body }, 202);
  return waitForBackup(options, job.parse(await started.json()).data);
}

export async function resumeBackup(options: Request) {
  const response = await request("/current", options);
  const { data } = current.parse(await response.json());
  return waitForBackup(options, data);
}

function waitForBackup(options: Request, started: BackupDto | null) {
  return awaitBackup(options.signal, started, async (id) => {
    const response = await request(`/${id}`, options);
    return job.parse(await response.json()).data;
  });
}

export async function awaitBackup(
  signal: AbortSignal,
  started: BackupDto | null,
  status: (id: string) => Promise<BackupDto>
) {
  if (!started) throw new BackupError("No existing backup is available.");
  let current = started;
  for (let count = 0; current.status !== "ready"; count++) {
    if (current.status === "failed") {
      throw new BackupError(
        failures.get(current.failureReason ?? "") ?? "The server couldn’t create this backup."
      );
    }
    if (count === 90) throw new BackupError("The backup is still running. Check again later.");
    await wait(signal);
    current = await status(started.id);
    if (current.id !== started.id) throw new Error("Unexpected backup ID");
  }
  return current;
}

export async function uploadBackup(
  options: Request,
  action: "preview" | "merge" | "replace",
  { file, password }: Archive,
  preview?: BackupPreviewDto,
  reassign = false
): Promise<BackupPreviewDto> {
  const encrypted = password !== undefined;
  if (!file.size || file.size > (encrypted ? 1025 : 1024) * mib)
    throw new BackupError("Choose a nonempty backup within the 1 GiB limit.");
  let body: Blob | FormData;
  if (encrypted) {
    body = new FormData();
    body.append("password", backupPasswordRequestSchema.parse({ password }).password);
    body.append("file", file, "backup.zip.age");
  } else {
    body = file.slice(0, file.size, "application/zip");
  }
  if (action === "replace" && !preview?.replacementToken)
    throw new BackupError("Preview a full account backup before replacing your data.");
  const query = action === "merge" && reassign ? "?reassign=foreign" : "";
  const response = await request(`/${action}${encrypted ? "/encrypted" : ""}${query}`, {
    ...options,
    body,
    ifMatch: action === "replace" ? `"REPLACE-${preview?.replacementToken}"` : undefined,
    timeoutMs: transferTimeout,
  });
  const result = summary.parse(await response.json()).data;
  if (preview) checkRestore(result, preview);
  return result;
}

export function checkRestore(result: BackupPreviewDto, preview: BackupPreviewDto) {
  const { replacementToken: _, ...counts } = preview;
  if (JSON.stringify(result) !== JSON.stringify(counts))
    throw new Error("Unexpected restore result");
}

const tooLarge =
  "This browser can download up to 64 MiB. Select fewer projects, omit attachments or use a browser with direct file saving.";

// Check the bytes received even for chunked age downloads. Throwing before
// close aborts the writable file instead of committing an incomplete archive.
function checkSize(minimum: number, maximum: number, buffered = false) {
  let total = 0;
  return new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      total += chunk.byteLength;
      if (buffered && total > memoryLimit) throw new BackupError(tooLarge);
      if (total > maximum) throw new Error("Invalid backup size");
      controller.enqueue(chunk);
    },
    flush() {
      if (total < minimum) throw new Error("Incomplete backup");
    },
  });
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
  return { isBuffered: !file, save };
}

export async function downloadBackup(
  options: Request,
  { id, sizeBytes }: BackupDto,
  password?: string
) {
  if (!sizeBytes) throw new Error("Missing backup size");
  const encrypted = password !== undefined;
  const body = encrypted ? backupPasswordRequestSchema.parse({ password }) : undefined;
  const target = await chooseTarget(encrypted);
  if (target.isBuffered && sizeBytes > memoryLimit) throw new BackupError(tooLarge);
  const response = await request(`/${id}/download`, {
    ...options,
    body,
    timeoutMs: transferTimeout,
  });
  const type = encrypted ? "application/octet-stream" : "application/zip";
  if (!response.body || response.headers.get("content-type") !== type)
    throw new Error("Invalid backup response");
  const checked = response.body.pipeThrough(
    checkSize(sizeBytes + (encrypted ? 1 : 0), sizeBytes + (encrypted ? mib : 0), target.isBuffered)
  );
  await target.save(checked, options.signal);
}
