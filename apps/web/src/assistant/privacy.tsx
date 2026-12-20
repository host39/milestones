import type { AssistantAccess } from "@web/assistant/api";
import { useCallback, useEffect, useRef, useState } from "react";

export function useProjectPrivacy(access: AssistantAccess, projectId?: string) {
  const [state, setState] = useState<{ excluded?: boolean; saving?: boolean; error?: boolean }>({});
  const active = useRef<AbortController>(null);

  const change = useCallback(
    async (excluded?: boolean) => {
      if (!projectId || active.current) return;
      const request = new AbortController();
      active.current = request;
      setState((current) => ({ ...current, saving: excluded !== undefined, error: false }));
      try {
        const saved = await access.privacy(projectId, request.signal, excluded);
        if (!request.signal.aborted) setState({ excluded: saved });
      } catch {
        if (!request.signal.aborted)
          setState((current) => ({ ...current, saving: false, error: true }));
      } finally {
        if (active.current === request) active.current = null;
      }
    },
    [access, projectId]
  );

  useEffect(() => {
    void change();
    return () => {
      active.current?.abort();
      active.current = null;
    };
  }, [change]);

  return { ...state, change };
}

export function ProjectPrivacy({
  privacy,
  canEdit,
  disabled,
}: {
  privacy: ReturnType<typeof useProjectPrivacy>;
  canEdit: boolean;
  disabled: boolean;
}) {
  return (
    <>
      {privacy.excluded && <p role="status">This project is excluded from Ask AI.</p>}
      {canEdit && privacy.error && <p role="alert">Couldn’t load or save the Assistant setting.</p>}
      {canEdit && (privacy.excluded !== undefined || privacy.error) && (
        <button
          type="button"
          className="control"
          disabled={disabled || privacy.saving}
          onClick={() => void privacy.change(privacy.error ? undefined : !privacy.excluded)}
        >
          {privacyLabel(privacy)}
        </button>
      )}
    </>
  );
}

function privacyLabel(privacy: ReturnType<typeof useProjectPrivacy>) {
  if (privacy.saving) return "Saving Assistant Setting…";
  if (privacy.error) return "Retry Assistant Setting";
  return privacy.excluded ? "Allow Project in Ask AI" : "Exclude Project From Ask AI";
}
