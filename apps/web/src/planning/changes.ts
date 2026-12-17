import { useEffect } from "react";

const reconnectDelays = [1000, 2000, 4000, 8000, 16000];

export function usePlanningChanges(invalidate: () => void, recheck: () => void) {
  useEffect(() => {
    let source: EventSource | undefined;
    let cursor: string | undefined;
    let checkedSession = false;
    let failures = 0;
    let retry: number | undefined;

    function close() {
      source?.close();
      source = undefined;
    }

    function suspend() {
      close();
      window.clearTimeout(retry);
      retry = undefined;
      failures = 0;
    }

    function connect() {
      if (document.hidden || source || retry !== undefined) return;
      const stream = new EventSource("/web/api/v1/changes/stream");
      source = stream;
      stream.addEventListener("cursor", ({ data }: MessageEvent<unknown>) => {
        if (source !== stream || typeof data !== "string" || !/^(0|[1-9][0-9]{0,18})$/.test(data))
          return;
        failures = 0;
        checkedSession = false;
        if (data === cursor) return;
        cursor = data;
        invalidate();
      });
      stream.onerror = () => {
        // Leave a native reconnect alone. A terminal response has no readable HTTP status.
        if (source !== stream || stream.readyState !== EventSource.CLOSED) return;
        close();
        if (!checkedSession) {
          checkedSession = true;
          recheck();
        }
        const delay = reconnectDelays[failures++];
        if (document.hidden || delay === undefined) return;
        retry = window.setTimeout(() => {
          retry = undefined;
          connect();
        }, delay);
      };
    }

    function visibility() {
      if (document.hidden) suspend();
      else connect();
    }

    connect();
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", suspend);
    window.addEventListener("pageshow", connect);
    return () => {
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", suspend);
      window.removeEventListener("pageshow", connect);
      suspend();
    };
  }, [invalidate, recheck]);
}
