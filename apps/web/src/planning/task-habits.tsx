import type { AppLinkDto, TaskDto } from "@milestones/contracts";
import {
  changeTaskLink,
  getHabitsConnection,
  getTaskLinks,
  type HabitsConnection,
  type HabitsSession,
  HabitsSignInError,
  habitPage,
  signInHabits,
} from "@web/api/habits";
import { getTask, taskETag } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import { useHabitsSession } from "@web/planning/habits-session";
import { type FormEvent, useCallback, useEffect, useId, useRef, useState } from "react";

type Snapshot = Awaited<ReturnType<typeof getTaskLinks>>;

type Props = {
  task: TaskDto;
  owner: string;
  online: boolean;
  locked: boolean;
  expire: () => void;
  reloadTask: () => void;
  begin: (request: AbortController) => boolean;
  finish: (request: AbortController, result: { task: TaskDto } | { error: unknown }) => void;
};

export function TaskHabits(props: Props) {
  const [connection, setConnection] = useState<HabitsConnection | null>();
  useEffect(() => {
    if (!props.online) return;
    const request = new AbortController();
    void getHabitsConnection(request.signal).then(
      (value) => {
        if (!request.signal.aborted) setConnection(value);
      },
      () => {
        // Settings are optional and other task actions remain available.
      }
    );
    return () => request.abort();
  }, [props.online]);

  if (!connection) return null;
  return <HabitsDisclosure {...props} connection={connection} />;
}

function HabitsDisclosure(props: Props & { connection: HabitsConnection }) {
  const [open, setOpen] = useState(false);
  return (
    <details className="dialog-form" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Habits</summary>
      {open && <HabitsFields {...props} />}
    </details>
  );
}

function useTaskLinks({ online, task, owner, expire }: Props) {
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [error, setError] = useState("");
  const reading = useRef<AbortController | null>(null);

  const reload = useCallback(() => {
    if (!online) return;
    reading.current?.abort();
    const request = new AbortController();
    reading.current = request;
    setSnapshot(undefined);
    setError("");
    void getTaskLinks(task, request.signal, owner).then(
      (value) => {
        if (!request.signal.aborted) setSnapshot(value);
      },
      (failure: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(failure)) expire();
        else setError("Couldn’t load habit links.");
      }
    );
  }, [expire, online, owner, task]);

  useEffect(() => {
    reload();
    return () => reading.current?.abort();
  }, [reload]);
  return { snapshot, error, reload };
}

function HabitsFields(props: Props & { connection: HabitsConnection }) {
  const { task, owner, locked, online, connection, reloadTask, begin, finish } = props;
  const { snapshot, error, reload } = useTaskLinks(props);
  const { session, connect, disconnect } = useHabitsSession(connection);
  const [expired, setExpired] = useState(false);
  const onExpired = useCallback(
    (issued: HabitsSession) => {
      disconnect(issued);
      setExpired(true);
    },
    [disconnect]
  );

  async function save(link: AppLinkDto, action: "link" | "unlink") {
    if (locked || !online || !snapshot || snapshot.etag !== taskETag(task)) return;
    const request = new AbortController();
    if (!begin(request)) return;
    try {
      await changeTaskLink(task, link, snapshot.etag, action, request.signal, owner);
      const latest = await getTask(task, request.signal, owner);
      finish(request, { task: latest });
    } catch (error) {
      finish(request, { error });
    }
  }

  if (!online) return <p>Habits is unavailable offline.</p>;
  if (!snapshot)
    return error ? (
      <div role="alert">
        <p>{error}</p>
        <button type="button" className="control" onClick={reload}>
          Refresh Habits
        </button>
      </div>
    ) : (
      <p role="status">Loading habit links…</p>
    );

  const stale = snapshot.etag !== taskETag(task);
  const links = snapshot.items.filter((link) => link.app === "habits");
  return (
    <>
      {!session && expired && <p role="status">Your Habits session expired. Sign in again.</p>}
      {!session && (
        <HabitsSignIn
          connection={connection}
          onSignIn={(session) => {
            connect({ connection, session });
            setExpired(false);
          }}
          disabled={locked}
        />
      )}
      {session && (
        <button type="button" className="control" onClick={() => disconnect(session)}>
          Sign Out of Habits
        </button>
      )}
      {stale && (
        <div role="status">
          <p>Task details changed. Refresh before editing habit links.</p>
          <button type="button" className="control" disabled={locked} onClick={reloadTask}>
            Refresh Task Details
          </button>
        </div>
      )}
      {links.length > 0 && (
        <ul aria-label="Linked Habits">
          {links.map((link) => (
            <li key={JSON.stringify([link.server, link.id])}>
              {link.server === connection.apiOrigin ? (
                <LinkedHabit
                  id={link.id}
                  connection={connection}
                  session={session}
                  onExpired={onExpired}
                />
              ) : (
                <p>Linked to a different Habits server.</p>
              )}
              <button
                type="button"
                className="control"
                disabled={locked || stale}
                onClick={() => void save(link, "unlink")}
              >
                Unlink Habit
              </button>
            </li>
          ))}
        </ul>
      )}
      {session && links.length === 0 && (
        <HabitPicker
          session={session}
          disabled={locked || stale}
          onExpired={onExpired}
          link={(id) => save({ app: "habits", server: connection.apiOrigin, id }, "link")}
        />
      )}
    </>
  );
}

function signInMessage(failure: unknown) {
  return failure instanceof HabitsSignInError && failure.status === 202
    ? "This connection doesn’t support two-step Habits sign-in yet."
    : "Couldn’t sign in to Habits. Check your account and try again.";
}

function HabitsSignIn({
  connection,
  disabled,
  onSignIn,
}: {
  connection: HabitsConnection;
  disabled: boolean;
  onSignIn: (session: HabitsSession) => void;
}) {
  const pending = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => () => pending.current?.abort(), []);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (disabled || pending.current) return;
    const form = event.currentTarget;
    const values = new FormData(form);
    const username = String(values.get("username") ?? "");
    const password = String(values.get("password") ?? "");
    form.reset();
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    setError("");
    try {
      const session = await signInHabits(connection, username, password, request.signal);
      if (request.signal.aborted) session.close();
      else onSignIn(session);
    } catch (failure) {
      if (!request.signal.aborted) setError(signInMessage(failure));
    } finally {
      pending.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  return (
    <form onSubmit={submit}>
      <fieldset disabled={disabled || busy}>
        <p>Connect to {connection.apiOrigin}. You’ll stay connected while this tab is open.</p>
        <label>
          Habits Username
          <input name="username" autoComplete="section-habits username" required />
        </label>
        <label>
          Habits Password
          <input
            name="password"
            type="password"
            autoComplete="section-habits current-password"
            required
          />
        </label>
        <button type="submit" className="control">
          {busy ? "Signing In…" : "Sign In to Habits"}
        </button>
        {error && <p role="alert">{error}</p>}
      </fieldset>
    </form>
  );
}

function usePeerData<T>(
  session: HabitsSession | undefined,
  load: (session: HabitsSession, signal: AbortSignal) => Promise<T>,
  onExpired: (session: HabitsSession) => void
) {
  const [value, setValue] = useState<{ session: HabitsSession; data: T }>();
  const [error, setError] = useState(false);
  const reading = useRef<AbortController | null>(null);

  const refresh = useCallback(() => {
    if (!session) return;
    reading.current?.abort();
    const request = new AbortController();
    reading.current = request;
    setValue(undefined);
    setError(false);
    void load(session, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setValue({ session, data });
      },
      (failure: unknown) => {
        if (request.signal.aborted) return;
        if (failure instanceof HabitsSignInError && failure.status === 401) onExpired(session);
        else setError(true);
      }
    );
  }, [load, onExpired, session]);

  useEffect(() => {
    refresh();
    return () => reading.current?.abort();
  }, [refresh]);
  return {
    result: value?.session === session ? value?.data : undefined,
    error,
    refresh,
  };
}

function list(session: HabitsSession, signal: AbortSignal) {
  return session.list(signal);
}

function HabitPicker({
  session,
  disabled,
  onExpired,
  link,
}: {
  session: HabitsSession;
  disabled: boolean;
  onExpired: (session: HabitsSession) => void;
  link: (id: string) => Promise<void>;
}) {
  const { result, error, refresh } = usePeerData(session, list, onExpired);
  const [choice, setChoice] = useState("");
  const label = useId();
  if (error)
    return (
      <div role="alert">
        <p>Couldn’t load your habits.</p>
        <button type="button" className="control" onClick={refresh}>
          Refresh Habits
        </button>
      </div>
    );
  if (!result) return <p role="status">Loading your habits…</p>;
  const habits = result.filter((habit) => !habit.archived);
  if (habits.length === 0) return <p>No active habits are available to link.</p>;
  const selected = habits.some(({ id }) => id === choice) ? choice : "";
  return (
    <>
      <label htmlFor={label}>
        Habit
        <select
          id={label}
          value={selected}
          disabled={disabled}
          onChange={(event) => setChoice(event.target.value)}
        >
          <option value="">Choose a habit</option>
          {habits.map(({ id, name }) => (
            <option key={id} value={id}>
              {name}
            </option>
          ))}
        </select>
      </label>
      <button
        type="button"
        className="control"
        disabled={disabled || !selected}
        onClick={() => void link(selected)}
      >
        Link Habit
      </button>
    </>
  );
}

function LinkedHabit({
  id,
  connection,
  session,
  onExpired,
}: {
  id: string;
  connection: HabitsConnection;
  session: HabitsSession | undefined;
  onExpired: (session: HabitsSession) => void;
}) {
  let href: string;
  try {
    href = habitPage(connection, id);
  } catch {
    return <p>This Habits link is invalid.</p>;
  }
  return (
    <>
      <a href={href} target="_blank" rel="noreferrer">
        Open in Habits
      </a>
      {session && <Summary key={id} id={id} session={session} onExpired={onExpired} />}
    </>
  );
}

function Summary({
  id,
  session,
  onExpired,
}: {
  id: string;
  session: HabitsSession;
  onExpired: (session: HabitsSession) => void;
}) {
  const load = useCallback(
    (session: HabitsSession, signal: AbortSignal) => session.summary(id, signal),
    [id]
  );
  const { result, error, refresh } = usePeerData(session, load, onExpired);
  return (
    <div>
      {result ? (
        <dl className="detail-fields">
          <div>
            <dt>Next Occurrence</dt>
            <dd>{result.nextOccurrence ?? "None Scheduled"}</dd>
          </div>
          <div>
            <dt>Total Completions</dt>
            <dd>{result.totalCompletions}</dd>
          </div>
          <div>
            <dt>Last Completion</dt>
            <dd>{result.lastCompletion ?? "None Yet"}</dd>
          </div>
        </dl>
      ) : error ? (
        <p role="alert">Couldn’t load the completion summary.</p>
      ) : (
        <p role="status">Loading completion summary…</p>
      )}
      <button type="button" className="control" disabled={!result && !error} onClick={refresh}>
        Refresh Summary
      </button>
    </div>
  );
}
