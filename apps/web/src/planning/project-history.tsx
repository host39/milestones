import type { ProjectProgressSampleDto } from "@milestones/contracts";
import { getProjectProgressHistory } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import { type Ref, useEffect, useRef, useState } from "react";

type HistoryAccess = {
  project: string;
  owner: string;
  expire: () => void;
};

const dayMs = 86_400_000;
const historyRanges = { all: 0, month: 30, quarter: 90 };
type HistoryRange = keyof typeof historyRanges;

export function ProjectHistory({
  ready,
  ...access
}: HistoryAccess & {
  ready: boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details
      className="view-summary progress-history"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Project Progress History</summary>
      {open && ready && <RecordedHistory {...access} />}
    </details>
  );
}

function RecordedHistory({ project, owner, expire }: HistoryAccess) {
  const [samples, setSamples] = useState<ProjectProgressSampleDto[] | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void getProjectProgressHistory(project, owner, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setSamples(data);
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setSamples("failed");
      }
    );
    return () => request.abort();
  }, [project, owner, expire]);

  if (samples === "failed") return <p role="alert">Couldn’t load progress history.</p>;
  if (!samples) return <p role="status">Loading progress history…</p>;
  if (!samples.length) return <p>No project observations have been recorded yet.</p>;
  return <HistoryResults samples={samples} />;
}

function saveHistory(blob: Blob, extension: "csv" | "png") {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.download = `milestones-project-progress.${extension}`;
  link.href = url;
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
  link.click();
}

export function HistoryResults({
  samples,
  downloads = true,
}: {
  samples: ProjectProgressSampleDto[];
  downloads?: boolean;
}) {
  const [range, setRange] = useState<HistoryRange>("all");
  const [exportError, setExportError] = useState(false);
  const chart = useRef<SVGSVGElement>(null);
  const last = samples[samples.length - 1].day;
  const days = historyRanges[range];
  const firstDay = Date.parse(last) - (days - 1) * dayMs;
  const visible = days ? samples.filter(({ day }) => Date.parse(day) >= firstDay) : samples;

  function exportCsv() {
    const records = visible.map(({ day, progress }) => `${day},${progress.total},${progress.done}`);
    saveHistory(
      new Blob(["date,total,done\r\n", records.join("\r\n"), "\r\n"], { type: "text/csv" }),
      "csv"
    );
  }

  async function exportPng() {
    if (!chart.current) return;
    setExportError(false);
    try {
      saveHistory(await chartImage(chart.current, visible[0].day, last), "png");
    } catch {
      setExportError(true);
    }
  }

  return (
    <>
      <p>Whole-project task counts recorded in UTC. Ranges end at the last observation.</p>
      <div className="view-summary-controls">
        <label>
          History Range
          <select value={range} onChange={(event) => setRange(event.target.value as HistoryRange)}>
            <option value="all">All Observations</option>
            <option value="month">Last 30 Days</option>
            <option value="quarter">Last 90 Days</option>
          </select>
        </label>
        {downloads && (
          <>
            <button type="button" className="control" onClick={exportCsv}>
              Download CSV
            </button>
            <button type="button" className="control" onClick={() => void exportPng()}>
              Download PNG
            </button>
          </>
        )}
      </div>
      {exportError && <p role="alert">Couldn’t export the progress chart.</p>}
      <HistoryChart samples={visible} chart={chart} />
      <table aria-label="Recorded project progress">
        <thead>
          <tr>
            <th scope="col">Date</th>
            <th scope="col">Total Tasks</th>
            <th scope="col">Done</th>
          </tr>
        </thead>
        <tbody>
          {visible.map(({ day, progress }) => (
            <tr key={day}>
              <th scope="row">{day}</th>
              <td>{progress.total}</td>
              <td>{progress.done}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

async function chartImage(svg: SVGSVGElement, first: string, last: string) {
  const chart = svg.cloneNode(true) as SVGSVGElement;
  chart.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  const paths = svg.querySelectorAll("rect");
  chart.querySelectorAll("rect").forEach((rect, index) => {
    rect.setAttribute("fill", getComputedStyle(paths[index]).fill);
  });
  const { width, height } = svg.viewBox.baseVal;
  chart.setAttribute("width", String(width));
  chart.setAttribute("height", String(height));
  const source = new XMLSerializer().serializeToString(chart);
  const url = URL.createObjectURL(new Blob([source], { type: "image/svg+xml" }));
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = width * 2;
    canvas.height = (height + 66) * 2;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Canvas unavailable");
    context.scale(2, 2);
    context.fillStyle = "#fff";
    context.fillRect(0, 0, width, height + 66);
    context.fillStyle = "#20242a";
    context.font = "bold 15px sans-serif";
    context.fillText("Project Progress History", 10, 20);
    context.font = "12px sans-serif";
    context.fillText(first === last ? first : `${first} – ${last}`, 10, 38);
    context.drawImage(image, 0, 44);
    const total = svg.querySelector(".progress-history-total");
    const done = svg.querySelector(".progress-history-done");
    if (total && done) {
      for (const [entry, label, left] of [
        [total, "Total Tasks", 10],
        [done, "Done", 110],
      ] as const) {
        context.fillStyle = getComputedStyle(entry).fill;
        context.fillRect(left, height + 51, 10, 10);
        context.fillStyle = "#20242a";
        context.fillText(label, left + 15, height + 60);
      }
    }
    return await new Promise<Blob>((resolve, reject) => {
      canvas.toBlob(
        (blob) => (blob ? resolve(blob) : reject(new Error("PNG unavailable"))),
        "image/png"
      );
    });
  } finally {
    URL.revokeObjectURL(url);
  }
}

function HistoryChart({
  samples,
  chart,
}: {
  samples: ProjectProgressSampleDto[];
  chart: Ref<SVGSVGElement>;
}) {
  const first = samples[0].day;
  const last = samples[samples.length - 1].day;
  const start = Date.parse(first);
  const span = (Date.parse(last) - start) / dayMs;
  const width = 640;
  const height = 120;
  const step = width / (span + 1);
  const bar = Math.min(step * 0.7, 18);
  const ceiling = Math.max(1, ...samples.map(({ progress }) => progress.total));
  return (
    <div aria-hidden="true">
      <div className="progress-history-key">
        <span>Total Tasks</span>
        <span>Done</span>
      </div>
      <svg
        ref={chart}
        viewBox={`0 0 ${width} ${height}`}
        className="progress-history-chart"
        aria-hidden="true"
      >
        {samples.map(({ day, progress }) => {
          const position = ((Date.parse(day) - start) / dayMs + 0.5) * step - bar / 2;
          const total = (progress.total / ceiling) * (height - 2);
          const done = (progress.done / ceiling) * (height - 2);
          return (
            <g key={day}>
              <rect
                className="progress-history-total"
                x={position}
                y={height - total}
                width={bar}
                height={total}
              />
              <rect
                className="progress-history-done"
                x={position}
                y={height - done}
                width={bar}
                height={done}
              />
            </g>
          );
        })}
      </svg>
      <div className="progress-history-dates">
        <span>{first}</span>
        {last !== first && <span>{last}</span>}
      </div>
    </div>
  );
}
