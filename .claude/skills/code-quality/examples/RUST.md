# Rust Examples

Each good version does the same job as the bad one. Names follow the [naming guide](../NAMING.md).

## Propagate Errors With `?`

```rust
// BAD
let user = match repository.get(id).await {
    Ok(user) => user,
    Err(error) => return Err(error),
};

// GOOD
let user = repository.get(id).await?;
```

## Return Early With `let else`

```rust
// BAD
let user = repository.find(id).await?;
if user.is_some() {
    let user = user.unwrap();
    Ok(user.name)
} else {
    Err(DomainError::not_found("User not found"))
}

// GOOD
let Some(user) = repository.find(id).await? else {
    return Err(DomainError::not_found("User not found"));
};
Ok(user.name)
```

## No `unwrap` Outside Tests

```rust
// BAD
let port: u16 = env.get("PORT").unwrap().parse().unwrap();

// GOOD
let port: u16 = env
    .get("PORT")
    .ok_or(ConfigError::Missing("PORT"))?
    .parse()
    .map_err(|error| ConfigError::Invalid("PORT", error))?;
```

## Combinators Over Pass-Through Matches

```rust
// BAD
let label = match widget.label {
    Some(label) => Some(label.trim().to_owned()),
    None => None,
};

// GOOD
let label = widget.label.map(|label| label.trim().to_owned());
```

## Iterators Over Index Loops

```rust
// BAD
let mut total = 0;
for i in 0..items.len() {
    total += items[i].amount;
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

## Short Names in Context

```rust
// BAD
impl WidgetService {
    pub async fn get_widget_by_widget_id(&self, widget_id: WidgetId) -> Result<Widget, DomainError> {}
}

// GOOD
impl WidgetService {
    pub async fn get(&self, id: WidgetId) -> Result<Widget, DomainError> {}
}
```

## No Single-Use Variable or Echo Comment

```rust
// BAD
// Create the widget
let result = service.create(input).await?;
Ok(Json(result))

// GOOD
Ok(Json(service.create(input).await?))
```

## One Query Instead of N+1

```rust
// BAD
let mut labels = Vec::new();
for widget in &widgets {
    labels.extend(repository.labels(widget.id).await?);
}

// GOOD
let ids: Vec<WidgetId> = widgets.iter().map(|widget| widget.id).collect();
let labels = repository.labels(&ids).await?; // WHERE widget_id = ANY($1)
```

## Independent Reads in Parallel

```rust
// BAD
let widgets = widgets.list(owner).await?;
let labels = labels.list(owner).await?;

// GOOD (outside a transaction, within the pool's limit)
let (widgets, labels) = tokio::try_join!(widgets.list(owner), labels.list(owner))?;
```

## Blocking Work Off the Executor

```rust
// BAD
let bytes = std::fs::read(&path)?;
let digest = hash(&password);

// GOOD
let bytes = tokio::fs::read(&path).await?;
let permit = HASHING.try_acquire().map_err(|_| AppError::Busy)?;
let digest = tokio::task::spawn_blocking(move || {
    let _permit = permit;
    hash(&password)
})
.await?;
```

`HASHING` is a `static` semaphore with about as many permits as cores. The closure keeps the permit, because the work goes on when the request is canceled.
