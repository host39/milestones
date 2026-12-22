import type { ListResponse, McpActionDto, McpSettingsDto, ProjectDto } from "@milestones/contracts";
import type { AccessTokenResponse } from "@rsauth/contracts";
import { ApiError } from "@web/api/errors";
import {
  listAccessTokens,
  listMcpActions,
  readMcpSettings,
  revokeAccessToken,
  saveMcpSettings,
} from "@web/api/mcp";
import { unauthorized } from "@web/planning/data";
import { Modal } from "@web/workspace/controls";
import { useCallback, useEffect, useRef, useState } from "react";

const maxProjects = 100;
const pageSize = 10;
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
          listAccessTokens(owner, signal),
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
        {settings.enabled && (
          <Connections
            tokens={tokens}
            busy={busy}
            revoke={(id) => void run((signal) => revokeAccessToken(owner, id, signal))}
          />
        )}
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
      {enabled && (
        <>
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
        </>
      )}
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
  busy,
  revoke,
}: {
  tokens: AccessTokenResponse[];
  busy: boolean;
  revoke: (id: string) => void;
}) {
  return (
    <section>
      <h3>Connections</h3>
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
    </section>
  );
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
  const [page, setPage] = useState<ListResponse<McpActionDto> | "failed">();
  const names = new Map(tokens.map(({ id, name }) => [id, name]));
  const failed = useCallback(
    (error: unknown) => {
      if (unauthorized(error)) expire();
      else setPage("failed");
    },
    [expire]
  );
  useEffect(() => {
    const request = new AbortController();
    void listMcpActions(owner, { limit: pageSize, offset }, request.signal).then(
      (result) => {
        if (!request.signal.aborted) setPage(result);
      },
      (error: unknown) => {
        if (!request.signal.aborted) failed(error);
      }
    );
    return () => request.abort();
  }, [owner, offset, failed]);
  if (!page) return null;
  return (
    <section>
      <h3>Recent Changes</h3>
      {page === "failed" && <p role="alert">Couldn’t load recent changes.</p>}
      {page !== "failed" && !page.total && <p className="empty">No changes yet</p>}
      {page !== "failed" && page.total > 0 && (
        <ul className="token-list">
          {page.items.map(({ id, tool, tokenId, outcome, occurredAt }) => (
            <li key={id}>
              <span>
                <code>{tool}</code>
                <small>
                  {names.get(tokenId) ?? "Disconnected app"}, {formatTime(occurredAt)}
                </small>
              </span>
              <span className={outcome === "succeeded" ? "status" : "risk"}>
                {outcomes[outcome]}
              </span>
            </li>
          ))}
        </ul>
      )}
      {page !== "failed" && page.total > pageSize && (
        <div className="form-actions">
          <button
            type="button"
            className="control"
            disabled={offset === 0}
            onClick={() => setOffset(offset - pageSize)}
          >
            Newer
          </button>
          <button
            type="button"
            className="control"
            disabled={offset + pageSize >= page.total}
            onClick={() => setOffset(offset + pageSize)}
          >
            Older
          </button>
        </div>
      )}
    </section>
  );
}
