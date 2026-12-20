import type { ProjectDto } from "@milestones/contracts";
import { today } from "@web/workspace/model";

const calendarDate = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeZone: "UTC",
});

export function ProjectDeadline({ date, status }: { date: string; status: ProjectDto["status"] }) {
  const overdue = status !== "completed" && date < today;
  return (
    <small className={overdue ? "risk" : undefined}>
      {overdue ? "Overdue · " : "Due "}
      <time dateTime={date}>{calendarDate.format(new Date(date))}</time>
    </small>
  );
}
