# Node

For servers with Hono, Drizzle and PostgreSQL, and for the TypeScript language in every other place. [React](REACT.md) adds its own rules.

## Commands

| Step | Command |
| --- | --- |
| Format and lint | `pnpm biome check --write .`, and `pnpm biome ci --error-on-warnings .` to verify |
| Types | `pnpm -r --parallel type-check`, where each package runs `tsc --noEmit` |
| Test | `pnpm test` |
| API tests | The repository's Bruno or HTTP test command, against a disposable database |
| Boundaries | `pnpm boundaries`, for example dependency-cruiser with the compiler's `tsconfig` so that it resolves the aliases |
| Build | The production build of each app that a release ships |
| Dependencies | `pnpm audit --prod` |

`biome ci` without `--error-on-warnings` passes when a rule is only a warning.

## Rules

| Rule | Fails when |
| --- | --- |
| **NODE-01** The compiler is strict, with `noUncheckedIndexedAccess` in new projects. | `strict` is off, or a new project leaves the second one out. |
| **NODE-02** No `any`, no non-null assertion, no double cast and no `@ts-ignore`. Narrow with a guard, or parse. | One of them stands in changed code. `as const` and `satisfies` are fine. |
| **NODE-03** Parse at the boundary with a schema, also for settings, queue messages and answers of other systems. | An `as` turns outside data into a type. |
| **NODE-04** Closed sets are constant arrays, and the type, the validator and the database values come from them. Results with variants are discriminated unions. | The list of values stands twice, a TypeScript `enum` appears, or optional fields and flags describe variants. |
| **NODE-05** Text from a query, header or setting becomes a boolean by comparing it. | `coerce.boolean` or a truthiness test reads `"false"` as true. |
| **NODE-06** Every promise is awaited, returned or handled. Independent work runs in `Promise.all`, with a cap when the number of items is open. | A call is left floating without a reason, or a `then` chain is neither awaited, returned nor caught. |
| **NODE-07** Use named exports and alias imports. Default exports exist only where a framework needs them. | A relative import stands where the project has an alias, or a wildcard export opens a package. |
| **NODE-08** One factory builds the application from its configuration, database, logger and services. The server, the serverless entry and the tests all call it. | A test builds another application than the one that ships, or a module opens a connection when it is imported. |
| **NODE-09** Each resource has one Hono router, mounted with `app.route()`. Handlers know the type of their environment. | A handler takes a bare `Context` and casts what it reads from it. |
| **NODE-10** Services and entities are classes with private readonly fields, or plain functions, as the repository does it. Entities do not change in place. | A handler changes an entity's fields. |
| **NODE-11** `null` means that a value is stored as empty. `undefined` means that it was not mentioned. | An update cannot tell the two apart. |
| **NODE-12** Drizzle queries select the columns they need. | A list loads large or secret columns that it does not return. |
| **NODE-13** Logs go through the project's logger. | `console` stands outside the logging module. |

Tests stand beside the code or in the package's test folder, as the repository does it. Prefer fakes that behave like the real thing to module mocks.
