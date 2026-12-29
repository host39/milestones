# TypeScript Examples

Each good version does the same job as the bad one. Names follow the [naming guide](../NAMING.md).

## No `any`

```typescript
// BAD
function sum(items: any[]): number {
  return items.reduce((total, item) => total + item.amount, 0);
}

// GOOD
function sum(items: Widget[]): number {
  return items.reduce((total, item) => total + item.amount, 0);
}
```

## Parse at the Boundary, Do Not Cast

```typescript
// BAD
const widget = (await response.json()) as Widget;

// GOOD
const widget = widgetSchema.parse(await response.json());
```

## Discriminated Unions Over Optional Flags

```typescript
// BAD
type Result = { ok: boolean; data?: Widget; error?: string };

// GOOD
type Result = { ok: true; data: Widget } | { ok: false; error: string };
```

## Narrow Instead of Asserting

```typescript
// BAD
const name = widgets.find((widget) => widget.id === id)!.name;

// GOOD
const widget = widgets.find((widget) => widget.id === id);
if (!widget) throw new Error('Widget not found');
const name = widget.name;
```

## Early Return Over Nesting

```typescript
// BAD
function quote(order?: Order) {
  if (order) {
    if (order.items.length > 0) {
      return sum(order.items);
    }
  }
  return 0;
}

// GOOD
function quote(order?: Order) {
  if (!order || order.items.length === 0) return 0;
  return sum(order.items);
}
```

## `async` and `await` Over Chains

```typescript
// BAD
function load(id: string) {
  return fetchWidget(id).then((widget) => fetchLabels(widget.id).then((labels) => ({ widget, labels })));
}

// GOOD
async function load(id: string) {
  const widget = await fetchWidget(id);
  return { widget, labels: await fetchLabels(widget.id) };
}
```

## Independent Requests in Parallel

```typescript
// BAD
const widgets = await listWidgets();
const labels = await listLabels();

// GOOD
const [widgets, labels] = await Promise.all([listWidgets(), listLabels()]);
```

## Short Names in Context

```typescript
// BAD (inside widgets/api.ts)
export async function fetchAllWidgetsForCurrentUser(): Promise<Widget[]> {}
const filteredWidgetsArray = widgets.filter((w) => w.open);

// GOOD
export async function list(): Promise<Widget[]> {}
const open = widgets.filter((widget) => widget.open);
```

## Derive State, Do Not Sync It

```tsx
// BAD
const [count, setCount] = useState(0);
useEffect(() => setCount(widgets.length), [widgets]);

// GOOD
const count = widgets.length;
```

## Cancel Stale Requests

```tsx
// BAD
useEffect(() => {
  search(query).then(setResults);
}, [query]);

// GOOD (inside a hook such as useSearch, with a client that passes the signal to fetch)
useEffect(() => {
  const controller = new AbortController();
  search(query, { signal: controller.signal })
    .then((found) => {
      if (!controller.signal.aborted) setResults(found);
    })
    .catch((error) => {
      if (!controller.signal.aborted) setError(error);
    });
  return () => controller.abort();
}, [query]);
```
