import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createProjectRequestSchema,
  createViewRequestSchema,
  moveBoardTaskRequestSchema,
  moveTaskRequestSchema,
  patchViewRequestSchema,
  viewSchema,
  viewValuesSchema,
} from "@milestones/contracts";

test("custom Board moves require a lossless field revision even when clearing a choice", () => {
  const input = {
    fieldId: "01994860-38b2-7123-8316-78234be12253",
    taskRevision: "12",
    previousId: null,
    nextId: null,
    value: null,
  };
  const fieldRevision = "9007199254741993";
  assert.deepEqual(moveBoardTaskRequestSchema.parse({ ...input, fieldRevision }), {
    ...input,
    fieldRevision,
  });
  assert.equal(moveBoardTaskRequestSchema.safeParse(input).success, false);
  assert.equal(moveBoardTaskRequestSchema.safeParse({ ...input, fieldRevision: 1 }).success, false);
});

test("saved views accept only live layouts and the writable fields", () => {
  for (const layout of ["table", "board", "roadmap"]) {
    const input = { title: "Plan", layout };
    assert.deepEqual(createViewRequestSchema.parse(input), input);
    assert.ok(
      createProjectRequestSchema.safeParse({ title: "Trip", initialLayout: layout }).success
    );
    assert.deepEqual(patchViewRequestSchema.parse({ layout }), { layout });
  }
  for (const input of [
    {},
    { title: " " },
    { layout: null },
    { layout: "Board" },
    { order: -1 },
    { order: 4294967296 },
    { order: null },
    { title: "A", projectId: "x" },
    { layout: "table", revision: "2" },
  ])
    assert.equal(patchViewRequestSchema.safeParse(input).success, false);
  assert.equal(createViewRequestSchema.safeParse({ title: "Plan" }).success, false);
  assert.equal(
    createProjectRequestSchema.safeParse({ title: "Trip", initialLayout: null }).success,
    false
  );
});

test("saved Board grouping can be set or cleared with an explicit mode", () => {
  for (const boardSwimlane of ["none", "priority"]) {
    assert.deepEqual(patchViewRequestSchema.parse({ boardSwimlane }), { boardSwimlane });
    assert.equal(
      createViewRequestSchema.safeParse({ title: "Board", layout: "board", boardSwimlane }).success,
      false
    );
  }
  for (const boardSwimlane of [null, "status", false])
    assert.equal(patchViewRequestSchema.safeParse({ boardSwimlane }).success, false);
});

test("view filters can be omitted, set, or explicitly cleared", () => {
  const input = { title: "Plan", layout: "table" };
  for (const filter of ["", " priority:high ", "😀".repeat(2048)]) {
    assert.deepEqual(createViewRequestSchema.parse({ ...input, filter }), { ...input, filter });
    assert.deepEqual(patchViewRequestSchema.parse({ filter }), { filter });
  }
  for (const filter of [null, 1, "😀".repeat(2049)]) {
    assert.equal(createViewRequestSchema.safeParse({ ...input, filter }).success, false);
    assert.equal(patchViewRequestSchema.safeParse({ filter }).success, false);
  }
});

test("view sorting accepts two distinct ordered levels or explicit manual order", () => {
  const input = { title: "Plan", layout: "table" };
  const first = { field: "priority", direction: "desc" };
  const second = { field: "due", direction: "asc" };
  for (const sort of [[], [first], [first, second]]) {
    assert.deepEqual(createViewRequestSchema.parse({ ...input, sort }), { ...input, sort });
    assert.deepEqual(patchViewRequestSchema.parse({ sort }), { sort });
  }
  for (const sort of [
    null,
    [{ ...first, direction: "down" }],
    [{ ...first, field: "order" }],
    [{ ...first, extra: true }],
    [first, { ...first, direction: "asc" }],
    [first, second, { ...first, field: "title" }],
  ]) {
    assert.equal(createViewRequestSchema.safeParse({ ...input, sort }).success, false);
    assert.equal(patchViewRequestSchema.safeParse({ sort }).success, false);
  }
});

test("visible fields are unique and previews match the bounded matrix", () => {
  const id = "018d0000-0000-7000-8000-0000000000ab";
  const ids = Array.from({ length: 100 }, (_, i) => id.slice(0, -2) + String(i).padStart(2, "0"));
  for (const visibleFieldIds of [[], ids]) {
    assert.deepEqual(patchViewRequestSchema.parse({ visibleFieldIds }), { visibleFieldIds });
  }
  for (const visibleFieldIds of [null, [id, id.toUpperCase()], [...ids, id], ["bad"]]) {
    assert.equal(patchViewRequestSchema.safeParse({ visibleFieldIds }).success, false);
  }
  assert.equal(
    patchViewRequestSchema.safeParse({ layout: "roadmap", visibleFieldIds: [id] }).success,
    false
  );
  const date = "2025-01-01T00:00:00Z";
  const field = {
    id,
    projectId: ids[0],
    title: "Memo",
    type: "text",
    unit: null,
    order: 0,
    revision: "1",
    createdAt: date,
    updatedAt: date,
  };
  const item = { taskId: ids[1], taskRevision: "2", values: [`${"😀".repeat(160)}…`] };
  const page = { boardFieldRevision: null, fields: [field], items: [item] };
  assert.deepEqual(viewValuesSchema.parse(page), page);
  for (const patch of [
    { boardFieldRevision: undefined },
    { items: [item, item] },
    { fields: [field, field] },
    { items: [{ ...item, values: [] }] },
    { items: [{ ...item, values: ["😀".repeat(162)] }] },
    {
      fields: ids.map((id) => ({ ...field, id })),
      items: ids.slice(0, 5).map((taskId) => ({ ...item, taskId, values: ids.map(() => null) })),
    },
  ]) {
    assert.equal(viewValuesSchema.safeParse({ ...page, ...patch }).success, false);
  }
});

test("view identities and revisions retain their precision", () => {
  const view = {
    id: "018d0000-0000-7000-8000-000000000001",
    projectId: "018d0000-0000-7000-8000-000000000002",
    title: "Board",
    layout: "board",
    boardColumnFieldId: null,
    boardSwimlane: "none",
    tableGrouping: "none",
    tableColumnWidths: {},
    tableColumns: [],
    visibleFieldIds: [],
    roadmapStartFieldId: null,
    roadmapEndFieldId: null,
    filter: "",
    sort: [],
    order: 4294967295,
    revision: "9223372036854775807",
    createdAt: "2025-01-01T00:00:00Z",
    updatedAt: "2025-01-01T00:00:00Z",
  };
  assert.deepEqual(viewSchema.parse(view), view);
  for (const invalid of [
    { revision: 1 },
    { revision: "9223372036854775808" },
    { projectId: "x" },
    { filter: undefined },
    { sort: undefined },
    { boardSwimlane: undefined },
    { boardSwimlane: null },
  ])
    assert.equal(viewSchema.safeParse({ ...view, ...invalid }).success, false);
});

test("task moves require both edges and a precise revision", () => {
  const id = "018d0000-0000-7000-8000-000000000001";
  const input = { taskRevision: "9223372036854775807", previousId: null, nextId: null };
  assert.deepEqual(moveTaskRequestSchema.parse(input), input);
  assert.ok(
    moveTaskRequestSchema.safeParse({ ...input, previousId: id, status: "inProgress" }).success
  );
  for (const invalid of [
    { previousId: undefined },
    { nextId: undefined },
    { previousId: id, nextId: id },
    { nextId: "bad" },
    { taskRevision: "0" },
    { taskRevision: "9223372036854775808" },
    { taskRevision: 1 },
    { status: null },
    { rank: 3 },
  ]) {
    assert.equal(moveTaskRequestSchema.safeParse({ ...input, ...invalid }).success, false);
  }
});

test("saved Table column widths accept bounded pixels and canonical column keys", () => {
  const field = "01994860-38b2-7123-8316-78234be12253";
  const tableColumnWidths = { title: 960, [field]: 88 };
  assert.deepEqual(patchViewRequestSchema.parse({ tableColumnWidths }), { tableColumnWidths });
  assert.deepEqual(patchViewRequestSchema.parse({ tableColumnWidths: {} }), {
    tableColumnWidths: {},
  });
  for (const widths of [
    null,
    { title: 87 },
    { due: 961 },
    { status: 91.5 },
    { extra: 120 },
    { [field.toUpperCase()]: 120 },
  ]) {
    assert.equal(patchViewRequestSchema.safeParse({ tableColumnWidths: widths }).success, false);
  }
  assert.equal(
    patchViewRequestSchema.safeParse({ layout: "board", tableColumnWidths }).success,
    false
  );
});

test("Table column settings require a unique ordered list with the Task column", () => {
  const custom = "01994860-38b2-7123-8316-abcdef122456";
  const order = ["status", custom, "title"];
  for (const tableColumns of [[], order]) {
    const patch = { tableColumns };
    assert.deepEqual(patchViewRequestSchema.parse(patch), patch);
  }
  for (const tableColumns of [
    null,
    ["status"],
    ["title", "title"],
    ["title", "unknown"],
    ["title", custom.toUpperCase()],
  ]) {
    assert.equal(patchViewRequestSchema.safeParse({ tableColumns }).success, false);
  }
  for (const layout of ["board", "roadmap"]) {
    assert.equal(patchViewRequestSchema.safeParse({ layout, tableColumns: order }).success, false);
  }
});
