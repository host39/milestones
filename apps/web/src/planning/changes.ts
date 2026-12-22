import { isEncrypted } from "@web/api/browser";
import { synchronize } from "@web/encryption/client";
import { useEffect, useRef, useState } from "react";

const firstReconnectDelay = 1000;
const maxReconnectDelay = 30_000;

export function usePlanningChanges(recheck: () => void, connected: boolean) {
  const latest = useRef(0);
  const [generation, setGeneration] = useState(0);
  useEffect(() => {
    if (!connected) return;
    let source: EventSource | undefined;
    let cursor: string | undefined;
    let checkedSession = false;
    let reconnectDelay = firstReconnectDelay;
    let retry: number | undefined;

    function close() {
      source?.close();
      source = undefined;
    }

    function suspend() {
      close();
      window.clearTimeout(retry);
      retry = undefined;
      reconnectDelay = firstReconnectDelay;
    }

    function connect() {
      if (document.hidden || source || retry !== undefined) return;
      const stream = new EventSource("/web/api/v1/changes/stream");
      source = stream;
      stream.addEventListener("cursor", ({ data }: MessageEvent<unknown>) => {
        if (source !== stream || typeof data !== "string" || !/^(0|[1-9][0-9]{0,18})$/.test(data))
          return;
        reconnectDelay = firstReconnectDelay;
        checkedSession = false;
        if (data === cursor) return;
        cursor = data;
        if (!isEncrypted()) return setGeneration(++latest.current);
        // The device answers from its own records, so it reads the change first.
        void synchronize().then(() => {
          if (source === stream) setGeneration(++latest.current);
        });
      });
      stream.onerror = () => {
        // Leave a native reconnect alone. A terminal response has no readable HTTP status.
        if (source !== stream || stream.readyState !== EventSource.CLOSED) return;
        close();
        if (!checkedSession) {
          checkedSession = true;
          recheck();
        }
        if (document.hidden) return;
        retry = window.setTimeout(() => {
          retry = undefined;
          connect();
        }, reconnectDelay);
        reconnectDelay = Math.min(reconnectDelay * 2, maxReconnectDelay);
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
  }, [recheck, connected]);
  return { generation, latest };
}
