import type { FieldChoice } from "@milestones/contracts";
import { readProjectFields, unauthorized } from "@web/planning/data";
import { useEffect, useState } from "react";

type Props = {
  projectId: string;
  value: string | null;
  change: (value: string | null) => void;
  disabled: boolean;
  expire: () => void;
};

export function BoardColumnField({ projectId, value, change, disabled, expire }: Props) {
  const [fields, setFields] = useState<FieldChoice[] | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void readProjectFields(projectId, request.signal).then(
      (result) => {
        if (!request.signal.aborted)
          setFields(result.filter(({ type }) => type === "singleSelect" || type === "iteration"));
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setFields("failed");
      }
    );
    return () => request.abort();
  }, [expire, projectId]);

  const choices = fields === "failed" ? undefined : fields;
  return (
    <>
      <label>
        Column Source
        <select
          value={value ?? ""}
          disabled={disabled || !choices}
          onChange={(event) => change(event.currentTarget.value || null)}
        >
          <option value="">Status</option>
          {value && !choices?.some((choice) => choice.id === value) && (
            <option value={value} disabled>
              Current column field
            </option>
          )}
          {choices?.map(({ id, title }) => (
            <option key={id} value={id}>
              {title}
            </option>
          ))}
        </select>
      </label>
      {fields === "failed" && <p role="alert">Couldn’t load column sources.</p>}
    </>
  );
}
