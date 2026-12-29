import {
  type AppendIterationsRequest,
  appendIterationsSchema,
  type CreateFieldRequest,
  convertFieldRequestSchema,
  createFieldRequestSchema,
  deleteFieldRequestSchema,
  detailsResponseSchema,
  type FieldDto,
  type FieldImpactDto,
  type FieldValueDto,
  fieldImpactSchema,
  fieldOptionsSchema,
  fieldSchema,
  fieldValueSchema,
  type IterationDto,
  type IterationScheduleDto,
  iterationBatchSchema,
  iterationScheduleSchema,
  iterationSchema,
  type PatchFieldRequest,
  type ProjectDto,
  patchFieldRequestSchema,
  type ReplaceFieldOptionsRequest,
  replaceFieldOptionsSchema,
  type TaskDto,
  type UpdateIterationRequest,
  updateIterationSchema,
} from "@milestones/contracts";
import {
  decode,
  PlanningDataError,
  PlanningProjectArchivedError,
  planningResponse,
  projectPath,
  taskETag,
  taskPath,
} from "@web/api/planning";

const fieldDetails = detailsResponseSchema(fieldSchema);
const impactDetails = detailsResponseSchema(fieldImpactSchema);
const optionDetails = detailsResponseSchema(fieldOptionsSchema);
const scheduleDetails = detailsResponseSchema(iterationScheduleSchema);
const iterationDetails = detailsResponseSchema(iterationSchema);
const batchDetails = detailsResponseSchema(iterationBatchSchema);
const valueDetails = detailsResponseSchema(fieldValueSchema.nullable());

function fieldPath(field: FieldDto) {
  return `${projectPath(field.projectId)}/fields/${fieldSchema.shape.id.parse(field.id)}`;
}

function tag(revision: string) {
  return `"${fieldSchema.shape.revision.parse(revision)}"`;
}

// No-op edits retain the revision. Never infer a new token from a successful status.
function writtenRevision(response: Response, before: string) {
  const header = response.headers.get("ETag");
  if (header === tag(before)) return before;
  const next = String(BigInt(before) + 1n);
  if (header !== tag(next)) throw new PlanningDataError();
  return next;
}

export async function createField(
  project: ProjectDto,
  input: CreateFieldRequest,
  signal: AbortSignal
) {
  if (project.archived) throw new PlanningProjectArchivedError();
  const response = await planningResponse(`${projectPath(project.id)}/fields`, {
    method: "POST",
    body: createFieldRequestSchema.parse(input),
    ifMatch: tag(project.revision),
    signal,
  });
  const { data } = await decode(response, fieldDetails);
  if (
    data.projectId !== project.id ||
    data.type !== input.type ||
    response.headers.get("ETag") !== tag(data.revision)
  )
    throw new PlanningDataError();
  return data;
}

export async function patchField(field: FieldDto, input: PatchFieldRequest, signal: AbortSignal) {
  if (field.type !== "number" && input.unit !== undefined) throw new PlanningDataError();
  const response = await planningResponse(fieldPath(field), {
    method: "PATCH",
    body: patchFieldRequestSchema.parse(input),
    ifMatch: tag(field.revision),
    signal,
  });
  const { data } = await decode(response, fieldDetails);
  if (
    data.projectId !== field.projectId ||
    data.id !== field.id ||
    data.type !== field.type ||
    writtenRevision(response, field.revision) !== data.revision
  )
    throw new PlanningDataError();
  return data;
}

export async function fieldImpact(field: FieldDto, signal: AbortSignal) {
  const response = await planningResponse(`${fieldPath(field)}/impact`, { signal });
  const { data } = await decode(response, impactDetails);
  if (
    response.headers.get("ETag") !== tag(field.revision) ||
    (field.type !== "text" && data.conversionTasks !== null)
  )
    throw new PlanningDataError();
  return data;
}

export async function deleteField(field: FieldDto, taskCount: number, signal: AbortSignal) {
  await planningResponse(fieldPath(field), {
    method: "DELETE",
    body: deleteFieldRequestSchema.parse({ taskCount }),
    ifMatch: tag(field.revision),
    signal,
  });
}

export async function convertField(
  field: FieldDto,
  tasks: NonNullable<FieldImpactDto["conversionTasks"]>,
  signal: AbortSignal
) {
  if (field.type !== "text") throw new PlanningDataError();
  const response = await planningResponse(
    `${fieldPath(field)}/convert`,
    {
      method: "POST",
      body: convertFieldRequestSchema.parse({ type: "singleSelect", tasks }),
      ifMatch: tag(field.revision),
      signal,
    },
    200
  );
  const { data } = await decode(response, fieldDetails);
  if (
    data.projectId !== field.projectId ||
    data.id !== field.id ||
    data.type !== "singleSelect" ||
    data.revision === field.revision ||
    writtenRevision(response, field.revision) !== data.revision
  )
    throw new PlanningDataError();
}

async function fieldRequest(
  field: FieldDto,
  path: string,
  signal: AbortSignal,
  body?: object,
  method: "PUT" | "POST" = "PUT"
) {
  const response = await planningResponse(
    `${fieldPath(field)}/${path}`,
    body ? { method, body, ifMatch: tag(field.revision), signal } : { signal }
  );
  if (body) {
    const revision = writtenRevision(response, field.revision);
    if (method === "POST" && revision === field.revision) throw new PlanningDataError();
  } else if (response.headers.get("ETag") !== tag(field.revision)) throw new PlanningDataError();
  return response;
}

export async function fieldOptions(
  field: FieldDto,
  signal: AbortSignal,
  input?: ReplaceFieldOptionsRequest
) {
  const response = await fieldRequest(
    field,
    "options",
    signal,
    input && replaceFieldOptionsSchema.parse(input)
  );
  const { data } = await decode(response, optionDetails);
  if (
    input &&
    (input.options.length !== data.options.length ||
      input.options.some(({ id }, index) => id && id !== data.options[index].id))
  )
    throw new PlanningDataError();
  return data.options;
}

export async function iterationSchedule(
  field: FieldDto,
  signal: AbortSignal,
  input?: IterationScheduleDto
) {
  const response = await fieldRequest(
    field,
    "iterations/schedule",
    signal,
    input && iterationScheduleSchema.parse(input)
  );
  return (await decode(response, scheduleDetails)).data.schedule;
}

export async function appendIterations(
  field: FieldDto,
  input: AppendIterationsRequest,
  signal: AbortSignal
) {
  const response = await fieldRequest(
    field,
    "iterations",
    signal,
    appendIterationsSchema.parse(input),
    "POST"
  );
  const {
    data: { iterations },
  } = await decode(response, batchDetails);
  if (
    iterations.length !== input.count ||
    iterations[0].firstDate !== input.firstDate ||
    new Set(iterations.map(({ id }) => id)).size !== iterations.length
  )
    throw new PlanningDataError();
}

export async function updateIteration(
  field: FieldDto,
  item: IterationDto,
  input: UpdateIterationRequest,
  signal: AbortSignal
) {
  const path = `iterations/${iterationSchema.shape.id.parse(item.id)}`;
  const response = await fieldRequest(field, path, signal, updateIterationSchema.parse(input));
  const { data } = await decode(response, iterationDetails);
  const changed = item.name !== input.name || item.durationDays !== input.durationDays;
  if (
    data.id !== item.id ||
    data.ordinal !== item.ordinal ||
    data.firstDate !== item.firstDate ||
    data.name !== input.name ||
    data.durationDays !== input.durationDays ||
    changed === (response.headers.get("ETag") === tag(field.revision))
  )
    throw new PlanningDataError();
}

function valuePath(task: TaskDto, field: FieldDto) {
  if (task.parentTaskId !== null || task.projectId !== field.projectId)
    throw new PlanningDataError();
  return `${taskPath(task)}/fields/${fieldSchema.shape.id.parse(field.id)}`;
}

export async function getFieldValue(task: TaskDto, field: FieldDto, signal: AbortSignal) {
  const response = await planningResponse(valuePath(task, field), { signal });
  const { data } = await decode(response, valueDetails);
  const earlierText =
    field.type === "singleSelect" && data?.type === "text" ? data.value : undefined;
  if (
    response.headers.get("ETag") !== taskETag(task) ||
    (data && data.type !== field.type && earlierText === undefined)
  )
    throw new PlanningDataError();
  return { current: data, earlierText };
}

export async function setFieldValue(
  task: TaskDto,
  field: FieldDto,
  value: FieldValueDto | null,
  signal: AbortSignal
) {
  if (value && value.type !== field.type) throw new PlanningDataError();
  const response = await planningResponse(valuePath(task, field), {
    method: value ? "PUT" : "DELETE",
    body: value ? fieldValueSchema.parse(value) : undefined,
    ifMatch: taskETag(task),
    fieldRevision: fieldSchema.shape.revision.parse(field.revision),
    signal,
  });
  if (value) {
    const { data } = await decode(response, valueDetails);
    if (data?.type !== value.type || data.value !== value.value) throw new PlanningDataError();
  }
  return { revision: writtenRevision(response, task.revision) };
}
