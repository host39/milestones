import { useState } from "react";

/** A download alone does not mean that the person saved it, or wants to forget anything. */
export function EarlierCopy({
  busy,
  attempt,
  save,
  accept,
}: {
  busy: boolean;
  attempt: (work: () => Promise<void>) => Promise<void>;
  save: () => Promise<string>;
  accept: (receipt: string) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [receipt, setReceipt] = useState("");
  const [reviewed, setReviewed] = useState(false);
  if (!open)
    return (
      <button type="button" className="control" disabled={busy} onClick={() => setOpen(true)}>
        Recover Earlier Copy
      </button>
    );

  function close() {
    setOpen(false);
    setReceipt("");
    setReviewed(false);
  }

  return (
    <div>
      <p>
        The server version is open now. Save the earlier planning records for goals and projects you
        own from this browser, then compare data.json in the ZIP and copy any changes you want to
        keep. Work shared with you, attachments, comments and status updates are excluded.
      </p>
      <p role="alert">
        Anyone with this ZIP can read it. Keep it somewhere private. Signing out or clearing the
        encrypted cache removes the earlier copy from this browser.
      </p>
      <button
        type="button"
        className="control"
        disabled={busy}
        onClick={() =>
          void attempt(async () => {
            setReceipt("");
            setReviewed(false);
            try {
              setReceipt(await save());
            } catch (error) {
              if (!(error instanceof DOMException && error.name === "AbortError")) throw error;
            }
          })
        }
      >
        Download Earlier ZIP
      </button>
      {receipt && (
        <>
          <label className="check-row">
            <input
              type="checkbox"
              disabled={busy}
              checked={reviewed}
              onChange={(event) => setReviewed(event.target.checked)}
            />
            I checked the ZIP and recovered everything I need. Delete the earlier copies from this
            browser, including records left out of the ZIP.
          </label>
          <button
            type="button"
            className="control"
            disabled={!reviewed || busy}
            onClick={() =>
              void attempt(async () => {
                setReviewed(false);
                setReceipt("");
                await accept(receipt);
              })
            }
          >
            Keep Server Version
          </button>
        </>
      )}
      <button type="button" className="control" disabled={busy} onClick={close}>
        Keep Both for Now
      </button>
    </div>
  );
}
