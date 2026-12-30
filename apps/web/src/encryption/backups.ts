import {
  type BackupPreviewDto,
  backupPreviewSchema,
  type ExportRequest,
} from "@milestones/contracts";
import { type Archive, BackupError, chooseTarget } from "@web/api/backups";
import { call, EncryptionError } from "@web/encryption/client";

/** The change may have arrived, or the page locks itself. */
const unclear = [
  "OFFLINE",
  "INTERNAL_ERROR",
  "ENCRYPTION_LOCKED",
  "ACCOUNT_CHANGED",
  "UNAUTHORIZED",
];

async function explained<T>(work: Promise<T>) {
  try {
    return await work;
  } catch (error) {
    if (error instanceof EncryptionError && error.message && !unclear.includes(error.code))
      throw new BackupError(error.message);
    throw error;
  }
}

/** Writes a backup on this device. The server gets nothing of it. */
export async function writeBackup(choice: ExportRequest, signal: AbortSignal, password?: string) {
  const target = await chooseTarget(password !== undefined);
  const { bytes, omissions } = await explained(
    call("backUp", { includeAttachments: true, ...choice }, password)
  );
  signal.throwIfAborted();
  await target.save(new Blob([bytes]).stream(), signal);
  return omissions;
}

/** Only this device's preserved private records. Do not fetch the current account. */
export async function savePrevious() {
  const target = await chooseTarget(false, "earlier-private");
  const [archive, receipt] = await call("previousBackup");
  await target.save(new Blob([archive]).stream(), new AbortController().signal);
  return receipt;
}

export async function readBackup(
  action: "preview" | "merge" | "replace",
  { file, password }: Archive,
  preview?: BackupPreviewDto,
  reassign = false
): Promise<BackupPreviewDto> {
  if (action === "preview")
    return backupPreviewSchema.parse(await explained(call("previewBackup", file, password)));
  const token = action === "replace" ? preview?.replacementToken : undefined;
  const transfer = action === "merge" && reassign ? preview?.transferToken : undefined;
  if (action === "replace" && !token)
    throw new BackupError("Preview a full account backup before replacing your data.");
  if (reassign && !transfer)
    throw new BackupError("Preview the backup before transferring its records.");
  return backupPreviewSchema.parse(
    await explained(call("restoreBackup", file, password, token, transfer))
  );
}
