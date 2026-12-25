import type { McpSettingsDto, ProjectDto } from "@milestones/contracts";
import type { AccessTokenResponse } from "@rsauth/contracts";
import { ApiError } from "@web/api/errors";
import {
  disconnectMcpConnections,
  listMcpActions,
  listMcpConnections,
  readMcpSettings,
  saveMcpSettings,
  undoMcpAction,
} from "@web/api/mcp";
import { unauthorized } from "@web/planning/data";
import { Pagination, pageSize } from "@web/planning/pagination";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { useCallback, useEffect, useRef, useState } from "react";

const maxProjects = 100;
const outcomes = { started: "Not Confirmed", succeeded: "Done", failed: "Failed" };
const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const formatTime = (value: string) => dateTime.format(new Date(value));

type Loaded = { settings: McpSettingsDto; tokens?: AccessTokenResponse[] };

function reason(error: unknown) {
  if (error instanceof ApiError && error.status === 400)
    return "Check the choices and try again. A selected project may have changed.";
  return "Couldn’t confirm the change. Try again.";
}

export function ConnectedApps({
  owner,
  projects,
  expire,
  close,
}: {
  owner: string;
  projects: ProjectDto[];
  expire: () => void;
  close: () => void;
}) {
  const [loaded, setLoaded] = useState<Loaded | "failed">();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef<AbortController>(null);
  useEffect(() => () => pending.current?.abort(), []);
  const load = useCallback(
    async (signal: AbortSignal) => {
      try {
        const [settings, tokens] = await Promise.all([
          readMcpSettings(owner, signal),
          listMcpConnections(owner, signal),
        ]);
        if (!signal.aborted) setLoaded({ settings, tokens });
      } catch (error) {
        if (signal.aborted) return;
        if (unauthorized(error)) expire();
        else setLoaded("failed");
      }
    },
    [owner, expire]
  );
  useEffect(() => {
    const request = new AbortController();
    void load(request.signal);
    return () => request.abort();
  }, [load]);

  async function run(operation: (signal: AbortSignal) => Promise<unknown>) {
    if (pending.current) return false;
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    setError("");
    try {
      await operation(request.signal);
      return !request.signal.aborted;
    } catch (error) {
      if (request.signal.aborted) return false;
      if (error instanceof ApiError && error.status === 401) expire();
      else setError(reason(error));
      return false;
    } finally {
      await load(request.signal);
      pending.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  function content() {
    if (!loaded) return <p role="status">Loading…</p>;
    if (loaded === "failed")
      return (
        <div className="empty">
          Couldn’t load connected apps
          <button type="button" className="control" onClick={() => void run(async () => undefined)}>
            Try Again
          </button>
        </div>
      );
    const { settings, tokens } = loaded;
    if (!tokens) return <p className="empty">This server has access tokens turned off</p>;
    return (
      <>
        <Access
          key={JSON.stringify(settings)}
          settings={settings}
          projects={projects}
          busy={busy}
          save={(next) => void run((signal) => saveMcpSettings(owner, next, signal))}
        />
        <Connections
          tokens={tokens}
          enabled={settings.enabled}
          busy={busy}
          revoke={(id) => void run((signal) => disconnectMcpConnections(owner, signal, id))}
          revokeAll={() => void run((signal) => disconnectMcpConnections(owner, signal))}
        />
        <Changes owner={owner} tokens={tokens} expire={expire} />
      </>
    );
  }

  return (
    <Modal title="Connected AI Apps" close={close}>
      <div className="dialog-form connected-apps">
        {error && <p role="alert">{error}</p>}
        {content()}
      </div>
    </Modal>
  );
}

function Access({
  settings,
  projects,
  busy,
  save,
}: {
  settings: McpSettingsDto;
  projects: ProjectDto[];
  busy: boolean;
  save: (settings: McpSettingsDto) => void;
}) {
  const [draft, setDraft] = useState(settings);
  const { enabled, allowDestructive, projectIds } = draft;
  const active = projects.filter(
    (project) => !project.archived || projectIds?.includes(project.id)
  );
  const invalid = projectIds?.length === 0;
  const changed = JSON.stringify(draft) !== JSON.stringify(settings);
  return (
    <section>
      <h3>Access</h3>
      <label className="check-row">
        <input
          type="checkbox"
          checked={enabled}
          disabled={busy}
          onChange={(event) => setDraft({ ...draft, enabled: event.currentTarget.checked })}
        />
        Let AI Apps Connect
      </label>
      <fieldset disabled={busy}>
        <legend>Defaults for New OAuth Connections</legend>
        <label className="check-row">
          <input
            type="checkbox"
            checked={allowDestructive}
            disabled={busy}
            onChange={(event) =>
              setDraft({ ...draft, allowDestructive: event.currentTarget.checked })
            }
          />
          Allow Deleting and Bulk Changes
        </label>
        <label>
          Projects
          <select
            value={projectIds ? "chosen" : "all"}
            disabled={busy}
            onChange={(event) =>
              setDraft({ ...draft, projectIds: event.currentTarget.value === "all" ? null : [] })
            }
          >
            <option value="all">All Projects</option>
            <option value="chosen">Chosen Projects</option>
          </select>
        </label>
        {projectIds && (
          <fieldset className="choice-list" disabled={busy}>
            <legend className="sr-only">Chosen projects</legend>
            {active.map(({ id, title }) => {
              const checked = projectIds.includes(id);
              return (
                <label className="check-row" key={id}>
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={!checked && projectIds.length >= maxProjects}
                    onChange={() =>
                      setDraft({
                        ...draft,
                        projectIds: checked
                          ? projectIds.filter((entry) => entry !== id)
                          : [...projectIds, id],
                      })
                    }
                  />
                  {title}
                </label>
              );
            })}
          </fieldset>
        )}
      </fieldset>
      <div className="form-actions">
        <button
          type="button"
          className="primary"
          disabled={busy || !changed || invalid}
          onClick={() => save(draft)}
        >
          Save Access
        </button>
      </div>
    </section>
  );
}

function Connections({
  tokens,
  enabled,
  busy,
  revoke,
  revokeAll,
}: {
  tokens: AccessTokenResponse[];
  enabled: boolean;
  busy: boolean;
  revoke: (id: string) => void;
  revokeAll: () => void;
}) {
  return (
    <section>
      <h3>Connections</h3>
      {!enabled && tokens.length > 0 && <p>Access is paused. Existing connections are saved.</p>}
      <dl className="detail-fields account-fields">
        <div>
          <dt>Server Address</dt>
          <dd>
            <code>{new URL("/mcp", window.location.origin).href}</code>
          </dd>
        </div>
      </dl>
      {tokens.length ? (
        <ul className="token-list">
          {tokens.map(({ id, name, scopes, expiresAt, lastUsedAt }) => (
            <li key={id}>
              <span>
                <strong>{name}</strong>
                <small>
                  {scopes.includes("write") ? "Read and write" : "Read only"}, expires{" "}
                  {formatTime(expiresAt)}
                  {lastUsedAt && `, last used ${formatTime(lastUsedAt)}`}
                </small>
              </span>
              <button
                type="button"
                className="control"
                aria-label={`Disconnect ${name}`}
                disabled={busy}
                onClick={() => revoke(id)}
              >
                Disconnect
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="empty">No connected apps</p>
      )}
      {tokens.length > 0 && (
        <button type="button" className="control" disabled={busy} onClick={revokeAll}>
          Disconnect All
        </button>
      )}
    </section>
  );
}

function explainUndo(error: unknown) {
  if (!(error instanceof ApiError)) return;
  if ([404, 412].includes(error.status) || error.code === "CHANGED_SINCE")
    return "This was changed again since, so it can’t be undone.";
  if (error.code === "CANNOT_UNDO") return "This can’t be undone anymore.";
}

function Changes({
  owner,
  tokens,
  expire,
}: {
  owner: string;
  tokens: AccessTokenResponse[];
  expire: () => void;
}) {
  const [offset, setOffset] = useState(0);
  const [skipped, setSkipped] = useState(0);
  const names = new Map(tokens.map(({ id, name }) => [id, name]));
  const read = useCallback(
    (signal: AbortSignal) => listMcpActions(owner, { limit: pageSize, offset }, signal),
    [owner, offset]
  );
  const { data, busy, error, change, retry } = useSection(read, expire, explainUndo);
  const undo = (id: string) => {
    setSkipped(0);
    void change(async (signal) => setSkipped((await undoMcpAction(owner, id, signal)).skipped));
  };

  function list() {
    if (!data || data === "failed")
      return <SectionStatus data={data} name="recent changes" retry={retry} />;
    if (!data.total) return <p className="empty">No changes yet</p>;
    return (
      <>
        {data.omitted > 0 && (
          <p role="status">
            Couldn’t display {data.omitted} {data.omitted === 1 ? "change" : "changes"} on this
            page.
          </p>
        )}
        <ul className="token-list" aria-label="Recent changes">
          {data.items.map(({ id, tool, tokenId, outcome, occurredAt, canUndo, undoneAt }) => (
            <li key={id}>
              <span>
                <code>{tool}</code>
                <small>
                  {names.get(tokenId) ?? "Disconnected app"}, {formatTime(occurredAt)}
                </small>
              </span>
              <span className={outcome === "succeeded" ? "status" : "risk"}>
                {undoneAt ? "Undone" : outcomes[outcome]}
              </span>
              {canUndo && (
                <button
                  type="button"
                  className="control"
                  aria-label={`Undo ${tool}, ${formatTime(occurredAt)}`}
                  disabled={busy}
                  onClick={() => undo(id)}
                >
                  Undo
                </button>
              )}
            </li>
          ))}
        </ul>
        <Pagination offset={offset} total={data.total} select={setOffset} disabled={busy} />
      </>
    );
  }

  return (
    <section>
      <h3>Recent Changes</h3>
      {list()}
      {error && <p role="alert">{error}</p>}
      {skipped > 0 && (
        <p role="status">
          {skipped === 1 ? "1 task was" : `${skipped} tasks were`} changed again since and stayed as{" "}
          {skipped === 1 ? "it is" : "they are"}.
        </p>
      )}
    </section>
  );
}
