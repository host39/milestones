import type { AttachmentDto, TaskDto } from "@milestones/contracts";
import { isEncrypted } from "@web/api/browser";
import { ApiError } from "@web/api/errors";
import { deleteFile, filePath, fileUrl, listFiles, uploadFile } from "@web/api/task-details";
import { saveFile } from "@web/encryption/client";
import { collect } from "@web/planning/data";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Paperclip, Trash2 } from "lucide-react";
import { useCallback } from "react";

function fileSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function FileName({ file }: { file: AttachmentDto }) {
  return (
    <>
      <Paperclip size={14} aria-hidden /> {file.fileName} <small>{fileSize(file.byteSize)}</small>
    </>
  );
}

function uploadError(error: unknown) {
  if (!(error instanceof ApiError)) return;
  if (error.status === 413) return "This file is too large for the server.";
  if (error.status === 422) return "Your file storage is full.";
}

export function TaskFiles({
  task,
  owner,
  locked,
  expire,
}: {
  task: TaskDto;
  owner: string;
  locked: boolean;
  expire: () => void;
}) {
  const read = useCallback(
    async (signal: AbortSignal) => {
      try {
        return await collect((page, signal) => listFiles(task, page, { owner, signal }), signal);
      } catch (error) {
        if (error instanceof ApiError && error.status === 503) return "disabled";
        throw error;
      }
    },
    [task, owner]
  );
  const { data, busy, error, change, retry } = useSection(read, expire, uploadError);
  if (!data || data === "failed") return <SectionStatus data={data} name="files" retry={retry} />;
  if (data === "disabled") return <p>This server has file storage turned off</p>;
  const disabled = busy || locked;
  return (
    <>
      {data.length ? (
        <ul className="token-list" aria-label="Task files">
          {data.map((file) => (
            <li key={file.id}>
              {isEncrypted() ? (
                <button
                  type="button"
                  className="text-button"
                  disabled={busy}
                  onClick={() => void change(() => saveFile(filePath(task, file)))}
                >
                  <FileName file={file} />
                </button>
              ) : (
                <a href={fileUrl(task, file)} download={file.fileName}>
                  <FileName file={file} />
                </a>
              )}
              <button
                type="button"
                className="icon-button"
                aria-label={`Delete ${file.fileName}`}
                disabled={disabled}
                onClick={() => void change((signal) => deleteFile(task, file, { owner, signal }))}
              >
                <Trash2 size={14} aria-hidden />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p>No files</p>
      )}
      <label>
        Add File
        <input
          type="file"
          disabled={disabled}
          onChange={(event) => {
            const input = event.currentTarget;
            const file = input.files?.[0];
            if (!file) return;
            void change((signal) => uploadFile(task, file, { owner, signal })).then(() => {
              input.value = "";
            });
          }}
        />
      </label>
      {busy && <p role="status">Saving…</p>}
      {error && <p role="alert">{error}</p>}
    </>
  );
}
