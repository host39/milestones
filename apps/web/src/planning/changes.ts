import { useEffect } from "react";

export function usePlanningChanges(invalidate: () => void, recheck: () => void) {
  useEffect(() => {
    let source: EventSource | undefined;
    let cursor: string | undefined;

    function close() {
      source?.close();
      source = undefined;
    }

    function connect() {
      if (document.hidden || source) return;
      const stream = new EventSource("/web/api/v1/changes/stream");
      let checkedSession = false;
      source = stream;
      stream.addEventListener("cursor", ({ data }: MessageEvent<unknown>) => {
        if (
          source !== stream ||
          typeof data !== "string" ||
          !/^(0|[1-9][0-9]{0,18})$/.test(data) ||
          data === cursor
        )
          return;
        cursor = data;
        invalidate();
      });
      stream.onerror = () => {
        // A normal stream deadline reconnects automatically. A rejected
        // connection has no readable HTTP status, so check the session once.
        if (source !== stream || checkedSession || stream.readyState !== EventSource.CLOSED) return;
        checkedSession = true;
        recheck();
      };
    }

    function visibility() {
      if (document.hidden) close();
      else connect();
    }

    connect();
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", close);
    window.addEventListener("pageshow", connect);
    return () => {
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", close);
      window.removeEventListener("pageshow", connect);
      close();
    };
  }, [invalidate, recheck]);
}
