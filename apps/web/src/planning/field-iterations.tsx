import {
  appendIterationsSchema,
  type IterationCadenceDto,
  type IterationDto,
  iterationScheduleSchema,
  renameIterationSchema,
} from "@milestones/contracts";
import { appendIterations, iterationSchedule, renameIteration } from "@web/api/fields";
import { calendar, type FieldEdit, useFieldData } from "@web/planning/field-data";
import { useState } from "react";

export function iterationLabel(cycle: IterationDto) {
  return `${cycle.name ?? `Iteration ${cycle.ordinal}`} · ${cycle.firstDate} – ${cycle.lastDate}`;
}

function Cadence({ schedule }: { schedule?: IterationCadenceDto | null }) {
  return (
    <>
      <label>
        Duration (Days)
        <input
          name="duration"
          type="number"
          required
          min="1"
          max="366"
          defaultValue={schedule?.durationDays ?? 14}
        />
      </label>
      <label>
        Break (Days)
        <input
          name="break"
          type="number"
          required
          min="0"
          max="365"
          defaultValue={schedule?.breakDays ?? 0}
        />
      </label>
    </>
  );
}

function cadence(data: FormData) {
  return { durationDays: Number(data.get("duration")), breakDays: Number(data.get("break")) };
}

export function Schedule({ field, save, failed }: FieldEdit) {
  const schedule = useFieldData((signal) => iterationSchedule(field, signal), failed);
  const [automatic, setAutomatic] = useState<boolean>();
  if (schedule === undefined) return <p role="status">Loading schedule…</p>;
  const enabled = automatic ?? !!schedule;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        const input = iterationScheduleSchema.safeParse({
          schedule: enabled ? cadence(new FormData(event.currentTarget)) : null,
        });
        if (input.success)
          save(async (signal) => {
            await iterationSchedule(field, signal, input.data);
          });
      }}
    >
      <label>
        Automatic Iterations
        <input
          type="checkbox"
          checked={enabled}
          onChange={(event) => setAutomatic(event.currentTarget.checked)}
        />
      </label>
      {enabled && <Cadence schedule={schedule} />}
      <div className="form-actions">
        <button type="submit" className="primary" disabled={!enabled && !schedule}>
          Save Schedule
        </button>
      </div>
    </form>
  );
}

export function Iterations({ field, save, failed }: FieldEdit) {
  const cycles = useFieldData((signal) => calendar(field, signal), failed);
  const [selected, setSelected] = useState("");
  const [error, setError] = useState("");
  if (!cycles) return <p role="status">Loading iterations…</p>;
  const last = cycles.at(-1);
  const item = cycles.find((cycle) => cycle.id === selected);
  return (
    <>
      {last && (
        <label>
          Iteration
          <select
            value={selected}
            onChange={(event) => {
              setSelected(event.currentTarget.value);
              setError("");
            }}
          >
            <option value="">New Iterations</option>
            {cycles.map((cycle) => (
              <option key={cycle.id} value={cycle.id}>
                {iterationLabel(cycle)}
              </option>
            ))}
          </select>
        </label>
      )}
      {item ? (
        <form
          key={item.id}
          onSubmit={(event) => {
            event.preventDefault();
            const name = String(new FormData(event.currentTarget).get("name")).trim() || null;
            if (!renameIterationSchema.safeParse({ name }).success)
              return setError("Use up to 64 printable characters.");
            save((signal) => renameIteration(field, item.id, name, signal));
          }}
        >
          <p>
            {item.firstDate} – {item.lastDate}
          </p>
          <label>
            Iteration Name
            <input
              name="name"
              defaultValue={item.name ?? ""}
              placeholder={`Iteration ${item.ordinal}`}
            />
          </label>
          <div className="form-actions">
            <button className="primary" type="submit">
              Rename Iteration
            </button>
          </div>
        </form>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const data = new FormData(event.currentTarget);
            const input = appendIterationsSchema.safeParse({
              firstDate: data.get("date"),
              count: Number(data.get("count")),
              ...cadence(data),
            });
            if (!input.success) return setError("Check the iteration dates and duration.");
            if (last && input.data.firstDate <= last.lastDate)
              return setError(`Start after ${last.lastDate}.`);
            save((signal) => appendIterations(field, input.data, signal));
          }}
        >
          {last && <p>Last iteration ends {last.lastDate}.</p>}
          <label>
            First Date
            <input
              type="date"
              name="date"
              min={last?.lastDate ?? "0001-01-01"}
              max="9999-12-31"
              required
            />
          </label>
          <Cadence />
          <label>
            Count
            <input type="number" name="count" min="1" max="52" required defaultValue="1" />
          </label>
          <div className="form-actions">
            <button className="primary" type="submit">
              Add Iterations
            </button>
          </div>
        </form>
      )}
      {error && <p role="alert">{error}</p>}
    </>
  );
}
