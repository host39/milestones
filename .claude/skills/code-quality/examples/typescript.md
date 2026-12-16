# TypeScript Examples

Short before and after pairs. Each "after" behaves the same as its "before".

## No `any`

```typescript
// BAD
function total(items: any[]): number {
  return items.reduce((sum, item) => sum + item.amount, 0);
}

// GOOD
function total(items: Widget[]): number {
  return items.reduce((sum, item) => sum + item.amount, 0);
}
```

## Discriminated Unions Over Optional Flags

```typescript
// BAD
type Result = { ok: boolean; data?: Widget; error?: string };

// GOOD
type Result = { ok: true; data: Widget } | { ok: false; error: string };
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

## Derive State, Do Not Sync It

```tsx
// BAD
const [count, setCount] = useState(0);
useEffect(() => setCount(widgets.length), [widgets]);

// GOOD
const count = widgets.length;
```

## Early Return Over Nesting

```typescript
// BAD
function label(widget?: Widget) {
  if (widget) {
    if (widget.name) {
      return widget.name;
    }
  }
  return 'Untitled';
}

// GOOD
function label(widget?: Widget) {
  return widget?.name || 'Untitled';
}
```

## Short Names in Context

```typescript
// BAD (inside widgets/api.ts)
export async function fetchAllWidgetsForCurrentUser(): Promise<Widget[]> {}

// GOOD
export async function list(): Promise<Widget[]> {}
```
