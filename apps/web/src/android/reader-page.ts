import {
  type Account,
  code,
  type Directory,
  type Editable,
  needsSession,
  pageSize,
  read,
  readDirectory,
  readViews,
  type SavedTable,
  type SavedViews,
  watch,
} from "@web/android/api";
import type { Selection } from "@web/android/selection";
import {
  type Dispatch,
  type SetStateAction,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

export type Page = Awaited<ReturnType<typeof read>>;
export type ProjectViews = SavedViews | "failed";

function staleTask(page: SavedTable, task: Editable) {
  // Saving can change membership or put the task on a different page.
  const row = page.items.find((item) => item.id === task.id);
  return (
    !!row &&
    (BigInt(row.revision) < BigInt(task.revision) ||
      (row.revision === task.revision &&
        (row.title !== task.title || row.status !== task.status || row.priority !== task.priority)))
  );
}

function stale(page: Page, { revision, saved, taskCheck }: Selection) {
  if (page.kind !== "board" && page.kind !== "roadmap" && page.kind !== "table") return false;
  if (revision && BigInt(page.view.revision) < BigInt(revision)) return true;
  if (page.kind === "table") return taskCheck ? staleTask(page, taskCheck) : false;
  if (page.kind !== "roadmap" || !saved) return false;
  // A date filter can legitimately remove the edited task from this view.
  const row = page.items.find((item) => item.id === saved.id);
  if (!row) return false;
  return (
    BigInt(row.revision) < BigInt(saved.taskRevision) ||
    (row.revision === saved.taskRevision &&
      page.view.revision === saved.viewRevision &&
      (row.start !== saved.start || row.end !== saved.end))
  );
}

function lastPage(page: Page, selection: Selection): Selection {
  if (page.kind !== "table") return { ...selection, offset: 0 };
  const offset = Math.max(0, Math.floor((page.total - 1) / pageSize) * pageSize);
  return { ...selection, offset, revision: page.view.revision };
}

function sameScope(previous: Selection, current: Selection) {
  return previous.url === current.url && previous.offset === current.offset;
}

export function useReaderPage({
  account,
  selection,
  select,
  verified,
  online,
  editing,
  drafting,
  moving,
  recheck,
  verify,
}: {
  account: Account;
  selection: Selection;
  select: Dispatch<SetStateAction<Selection>>;
  verified: boolean;
  online: boolean;
  editing: boolean;
  drafting: boolean;
  moving: boolean;
  recheck: () => void;
  verify: () => void;
}) {
  const [snapshot, setSnapshot] = useState<{
    account: Account;
    selection: Selection;
    page: Page | null;
    large?: boolean;
  }>();
  const [directory, setDirectory] = useState<Directory>();
  const [saved, setSaved] = useState<{ project: string; views: ProjectViews }>();
  const page =
    snapshot?.selection === selection && snapshot.account === account ? snapshot.page : undefined;
  const [unavailable, setUnavailable] = useState(false);
  const [dirty, setDirty] = useState(false);
  const connected = verified && online;
  const failures = useRef(0);
  const mounted = useRef<Account | undefined>(undefined);
  useLayoutEffect(() => {
    mounted.current = account;
    return () => {
      mounted.current = undefined;
    };
  }, [account]);
  const sessionError = useCallback(
    (error: unknown) => {
      if (!needsSession(error)) return false;
      if (mounted.current === account) recheck();
      return true;
    },
    [account, recheck]
  );
  useEffect(() => {
    if (connected && !unavailable)
      return watch(
        account,
        () => setDirty(true),
        verify,
        () => setUnavailable(true)
      );
  }, [account, connected, unavailable, verify]);

  // A page read covers only changes received before it began. Coalesce newer
  // events until the read settles and any conditional edit has closed.
  useEffect(() => {
    if (!connected || drafting || moving || page === undefined || (!dirty && page !== null)) return;
    if (selection.layout && !page) return;
    const reload = () => select((current) => ({ ...current }));
    if (page) return reload();
    const timer = window.setTimeout(reload, Math.min(30000, 1000 * 2 ** failures.current));
    return () => window.clearTimeout(timer);
  }, [dirty, drafting, moving, page, select, selection.layout, connected]);

  useEffect(() => {
    if (!verified) {
      setSnapshot(undefined);
      setDirectory(undefined);
      setSaved(undefined);
      return;
    }
    if (!online || editing || moving) return;
    const request = new AbortController();
    const { signal } = request;
    setDirty(false);
    const { project, picked, offset, layout, view } = selection;
    const projects = picked?.projectIds.length ? picked.projectIds : undefined;
    void read(account, { offset, project, projects, layout, view }, signal).then(
      (result) => {
        if (signal.aborted) return;
        if (stale(result, selection)) return setSnapshot({ account, selection, page: null });
        failures.current = 0;
        if (result.kind === "directory") setDirectory(result);
        else if (offset > 0 && !result.items.length) return select(lastPage(result, selection));
        setSnapshot({ account, selection, page: result });
      },
      (error: unknown) => {
        // Native may have cleared this session even after we stopped reading.
        if (sessionError(error) || signal.aborted || mounted.current !== account) return;
        failures.current++;
        setSnapshot({ account, selection, page: null, large: code(error) === "LARGE" });
      }
    );
    // Titles, progress and the list of views surround the page, so they never hold it back.
    if (project || projects)
      void readDirectory(account, signal).then((result) => {
        if (!signal.aborted) setDirectory(result);
      }, sessionError);
    if (project)
      void readViews(account, project).then(
        (views) => {
          if (!signal.aborted) setSaved({ project, views });
        },
        (error: unknown) => {
          if (!sessionError(error) && !signal.aborted) setSaved({ project, views: "failed" });
        }
      );
    return () => request.abort();
  }, [account, editing, moving, online, select, selection, sessionError, verified]);

  // Keep the page mounted during reloads to preserve scroll and focus.
  const shown =
    snapshot?.page && snapshot.account === account && sameScope(snapshot.selection, selection)
      ? snapshot.page
      : undefined;
  const currentRoadmap =
    page === null ? null : !dirty && page?.kind === "roadmap" ? page : undefined;
  return {
    page,
    shown,
    directory,
    views: saved && saved.project === selection.project ? saved.views : undefined,
    connected,
    // A new task cannot go stale. Goals and projects wait for the current list.
    ready: connected && Boolean(page) && (Boolean(selection.project) || !dirty),
    sessionError,
    unavailable,
    currentRoadmap,
    large: page === null && snapshot?.large,
    busy: moving || !connected || page !== shown || dirty,
  };
}
