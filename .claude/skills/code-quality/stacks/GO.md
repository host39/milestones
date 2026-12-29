# Go

For the few tools that use Go. New services use one of the other stacks unless the owner chooses Go.

## Commands

| Step | Command |
| --- | --- |
| Format | `gofmt -w .`, and `gofmt -l .` must print nothing |
| Lint | `go vet ./...` and `golangci-lint run` |
| Test | `go test ./...`, with `-race` where the platform supports it |
| Dependencies | `govulncheck ./...`, and `go mod tidy -diff` must print nothing |

## Rules

| Rule | Fails when |
| --- | --- |
| **GO-01** Return early and wrap errors with `%w`. Match them with `errors.Is` or `errors.As`. | Code compares error text or drops the cause. |
| **GO-02** Pass the context through every call that can wait. | `context.Background()` stands below an entry point. |
| **GO-03** Close what you open, and end each goroutine that you start. | A row set, a body or a goroutine has no end. |
| **GO-04** The package carries the name. | A function repeats its package. |
