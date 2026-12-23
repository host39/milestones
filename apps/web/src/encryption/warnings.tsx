import { PageTitle } from "@web/components/Layout/PageTitle";

type Props = {
  device: "browser" | "phone";
  busy?: boolean;
  confirm: () => void;
};

/** The device saw the account encrypted, and the server says that it is not. */
export function EncryptionOff({ device, busy, confirm }: Props) {
  return (
    <>
      <PageTitle page="Encryption Is Off" />
      <h1>Encryption Is Off</h1>
      <p>
        Your data was encrypted when you last used this {device}, and the server now says that it
        isn’t. Continue only if you turned encryption off yourself. Everything you add after that
        can be read by the server.
      </p>
      <button type="button" className="control" disabled={busy} onClick={confirm}>
        I Turned It Off
      </button>
    </>
  );
}

/** The server has older keys than the device saw. */
export function ServerBehind({ device, busy, confirm }: Props) {
  return (
    <>
      <PageTitle page="The Server Is Behind" />
      <h1>The Server Is Behind</h1>
      <p>
        It sent older keys than this {device} has seen. That happens after its administrator
        restored a backup, and also when somebody tampers with it. Continue only if the
        administrator says that it was a backup.
      </p>
      <button type="button" className="control" disabled={busy} onClick={confirm}>
        A Backup Was Restored
      </button>
    </>
  );
}
