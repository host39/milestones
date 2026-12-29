# Go Examples

Each good version does the same job as the bad one. Names follow the [naming guide](../NAMING.md).

## Return Early and Wrap Errors

```go
// BAD
user, err := repository.Get(ctx, id)
if err == nil {
    return user.Name, nil
} else {
    return "", errors.New("get user failed: " + err.Error())
}

// GOOD
user, err := repository.Get(ctx, id)
if err != nil {
    return "", fmt.Errorf("get user: %w", err)
}
return user.Name, nil
```

## Match Errors by Value

```go
// BAD
if strings.Contains(err.Error(), "no rows") {

// GOOD
if errors.Is(err, sql.ErrNoRows) {
```

## Let the Package Carry Context

```go
// BAD
package group
func (s *GroupService) CreateGroup(ctx context.Context, input CreateGroupInput) (Group, error) {}
func userFromEntity(entity Entity) User {}

// GOOD
package group
func (s *Service) Create(ctx context.Context, input CreateInput) (Group, error) {}
func toUser(entity Entity) User {}
```

## Size Slices Once

```go
// BAD
var names []string
for i := 0; i < len(users); i++ {
    names = append(names, users[i].Name)
}

// GOOD
names := make([]string, 0, len(users))
for _, user := range users {
    names = append(names, user.Name)
}
```

## Pass the Context, Close What You Open

```go
// BAD
rows, err := pool.Query(context.Background(), query)

// GOOD
rows, err := pool.Query(ctx, query)
if err != nil {
    return nil, fmt.Errorf("list users: %w", err)
}
defer rows.Close()
```
