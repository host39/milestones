import type { FieldDto } from "@milestones/contracts";
import type { SaveField } from "@web/planning/custom-fields";
import { readCalendar } from "@web/planning/data";
import { useEffect, useEffectEvent, useState } from "react";

export type FieldEdit = { field: FieldDto; save: SaveField; failed: (error: unknown) => void };

export function calendar(field: FieldDto, signal: AbortSignal) {
  return readCalendar(
    field.projectId,
    { fieldId: field.id, fieldRevision: field.revision },
    signal
  );
}

// A keyed editor gets one snapshot. Discard responses after switching fields or closing.
export function useFieldData<T>(
  read: (signal: AbortSignal) => Promise<T>,
  failed: FieldEdit["failed"]
) {
  const [data, setData] = useState<T>();
  const load = useEffectEvent(read);
  const reject = useEffectEvent(failed);
  useEffect(() => {
    const request = new AbortController();
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(30000)]);
    void load(signal).then(
      (result) => {
        if (!request.signal.aborted) setData(result);
      },
      (error: unknown) => {
        if (!request.signal.aborted) reject(error);
      }
    );
    return () => request.abort();
  }, []);
  return data;
}
