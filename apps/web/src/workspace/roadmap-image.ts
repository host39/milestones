function fittedText(context: CanvasRenderingContext2D, text: string, width: number) {
  if (context.measureText(text).width <= width) return text;
  const characters = Array.from(text);
  let length = characters.length;
  while (length > 0) {
    length -= 1;
    const cropped = `${characters.slice(0, length).join("")}…`;
    if (context.measureText(cropped).width <= width) return cropped;
  }
  return "";
}

type Position = (element: Element) => { x: number; y: number; width: number; height: number };

function drawRows(
  timeline: HTMLElement,
  context: CanvasRenderingContext2D,
  position: Position,
  color: string,
  line: string
) {
  for (const row of timeline.querySelectorAll(".timeline-row")) {
    const bounds = position(row);
    const background = getComputedStyle(row).backgroundColor;
    context.fillStyle = background;
    context.fillRect(bounds.x, bounds.y, bounds.width, bounds.height);
    context.fillStyle = line;
    context.fillRect(bounds.x, bounds.y + bounds.height - 1, bounds.width, 1);
    const name = row.querySelector(".task-name") ?? row.firstElementChild;
    if (name) {
      const area = position(name);
      const status = row.querySelector<HTMLElement>("[data-status]")?.dataset.status;
      const label = name.textContent?.trim() ?? "";
      context.fillStyle = color;
      context.font = "13px system-ui, sans-serif";
      context.fillText(
        fittedText(context, status ? `${label} · ${status}` : label, Math.max(0, area.width - 14)),
        Math.max(10, area.x),
        bounds.y + bounds.height / 2
      );
    }
    for (const tick of row.querySelectorAll(".timeline-dates > span")) {
      const area = position(tick);
      context.fillStyle = color;
      context.font = "12px system-ui, sans-serif";
      context.fillText(
        fittedText(context, tick.textContent ?? "", area.width - 6),
        area.x + 3,
        bounds.y + bounds.height / 2
      );
    }
  }
}

function drawMarks(timeline: HTMLElement, context: CanvasRenderingContext2D, position: Position) {
  for (const mark of timeline.querySelectorAll(
    ".today-line, .timeline-project-bar, .timeline-project-end, .timeline-bar"
  )) {
    const area = position(mark);
    const style = getComputedStyle(mark);
    if (mark.hasAttribute("data-point") || mark.classList.contains("timeline-project-end")) {
      context.save();
      context.translate(area.x + area.width / 2, area.y + area.height / 2);
      context.rotate(Math.PI / 4);
      context.fillStyle =
        style.getPropertyValue("--schedule-status").trim() || style.backgroundColor;
      context.fillRect(-4, -4, 8, 8);
      context.restore();
    } else {
      context.fillStyle = style.backgroundColor;
      context.fillRect(area.x, area.y, area.width, area.height);
    }
  }
}

function drawConnectors(
  timeline: HTMLElement,
  context: CanvasRenderingContext2D,
  box: DOMRect,
  heading: number
) {
  for (const curve of timeline.querySelectorAll<SVGPathElement>(
    ".timeline-links path[marker-end]"
  )) {
    const matrix = curve.getScreenCTM();
    const length = curve.getTotalLength();
    if (!matrix || !length) continue;
    const tip = curve.getPointAtLength(length).matrixTransform(matrix);
    const before = curve.getPointAtLength(Math.max(0, length - 10)).matrixTransform(matrix);
    context.save();
    context.translate(matrix.e - box.left, matrix.f - box.top + heading);
    context.scale(matrix.a, matrix.d);
    context.strokeStyle = getComputedStyle(curve).stroke;
    context.lineWidth = 1 / matrix.a;
    context.stroke(new Path2D(curve.getAttribute("d") ?? ""));
    context.restore();
    context.save();
    context.translate(tip.x - box.left, tip.y - box.top + heading);
    context.rotate(Math.atan2(tip.y - before.y, tip.x - before.x));
    context.fillStyle = getComputedStyle(curve).stroke;
    const head = new Path2D("M0 0 L-5 -3 L-5 3 Z");
    context.fill(head);
    context.restore();
  }
}

export async function downloadRoadmapImage(timeline: HTMLElement, title: string) {
  const box = timeline.getBoundingClientRect();
  const heading = 40;
  const height = box.height + heading;
  if (!box.width || box.width > 16_384 || height > 16_384 || box.width * height > 16_000_000) {
    throw new Error("Roadmap is too large to export");
  }
  const scale = Math.min(
    2,
    16_384 / Math.max(box.width, height),
    Math.sqrt(16_000_000 / (box.width * height))
  );
  const canvas = document.createElement("canvas");
  canvas.width = Math.ceil(box.width * scale);
  canvas.height = Math.ceil(height * scale);
  const context = canvas.getContext("2d");
  if (!context) throw new Error("Roadmap export unavailable");

  const theme = getComputedStyle(timeline);
  const color = theme.color;
  const line = theme.getPropertyValue("--ms-line").trim() || color;
  const position = (element: Element) => {
    const rect = element.getBoundingClientRect();
    return {
      x: rect.left - box.left,
      y: rect.top - box.top + heading,
      width: rect.width,
      height: rect.height,
    };
  };
  context.scale(scale, scale);
  context.fillStyle = theme.backgroundColor;
  context.fillRect(0, 0, box.width, height);
  context.fillStyle = color;
  context.font = "600 16px system-ui, sans-serif";
  context.textBaseline = "middle";
  context.fillText(fittedText(context, title, box.width - 20), 10, heading / 2);

  drawRows(timeline, context, position, color, line);
  drawMarks(timeline, context, position);
  drawConnectors(timeline, context, box, heading);

  const image = await new Promise<Blob>((resolve, reject) => {
    canvas.toBlob(
      (blob) => (blob ? resolve(blob) : reject(new Error("Roadmap export unavailable"))),
      "image/png"
    );
  });
  const url = URL.createObjectURL(image);
  const link = document.createElement("a");
  link.download = "milestones-roadmap.png";
  link.href = url;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
}
