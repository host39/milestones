# Rust Examples

Short before and after pairs. Each "after" behaves the same as its "before".

## Errors With `?`

```rust
// BAD
let user = match repository.get(id).await {
    Ok(user) => user,
    Err(error) => return Err(error),
};

// GOOD
let user = repository.get(id).await?;
```

## Iterators Over Index Loops

```rust
// BAD
let mut total = 0;
for index in 0..items.len() {
    total += items[index].amount;
}

// GOOD
let total: i64 = items.iter().map(|item| item.amount).sum();
```

## Conversions as Traits

```rust
// BAD
fn widget_from_row(row: WidgetRow) -> Widget {
    Widget { id: row.id, name: row.name }
}

// GOOD
impl From<WidgetRow> for Widget {
    fn from(row: WidgetRow) -> Self {
        Self { id: row.id, name: row.name }
    }
}
```

## Borrow Instead of Clone

```rust
// BAD
fn greet(name: String) -> String {
    format!("Hello, {name}")
}
greet(user.name.clone());

// GOOD
fn greet(name: &str) -> String {
    format!("Hello, {name}")
}
greet(&user.name);
```

## Enums Over Flags and Strings

```rust
// BAD
fn list(include_done: bool, order: &str) -> Vec<Widget> {}

// GOOD
enum Filter { Open, All }
enum Order { Newest, Oldest }
fn list(filter: Filter, order: Order) -> Vec<Widget> {}
```

## No Single-Use Variable

```rust
// BAD
let result = service.create(input).await?;
Ok(Json(result))

// GOOD
Ok(Json(service.create(input).await?))
```

## Independent Reads in Parallel

```rust
// BAD
let widgets = widgets.list(owner).await?;
let labels = labels.list(owner).await?;

// GOOD (outside a transaction; see the `parallel-db-reads` rule)
let (widgets, labels) = tokio::try_join!(widgets.list(owner), labels.list(owner))?;
```
