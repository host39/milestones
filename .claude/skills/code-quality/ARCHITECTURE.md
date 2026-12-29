# Architecture

These rules say where code belongs and what may depend on what. They apply to applications with an `apps/` and a `packages/` folder. The target's `docs/ARCHITECTURE.md` and decision records win where they differ, and a repository of another kind keeps the layout that fits it. A library, a desktop tool or a fork of another project does not need these folders.

Dependencies point inward. Adapters know the core, and the core knows no adapter. Each rule has a number, so that a review can name it.

## Choose the Architecture

| Rule | Fails when |
| --- | --- |
| **ARC-01** Choose the simplest architecture that meets today's requirements. | A package, service, queue, cache or layer can be removed and no written requirement fails. |
| **ARC-02** Match the pattern to the module. Use entities with behavior where a rule relates several fields or records. A plain list with create, edit and delete needs only a service and a repository. | A simple module gained aggregates, factories, events or a generic base class that no rule uses, or a service decides something that the record itself should refuse. |
| **ARC-03** Keep `docs/ARCHITECTURE.md` and the decision records true. They describe the design in the present tense, with rejected options in one section. | A document names a part that neither exists nor belongs to an open step of the roadmap, or a part exists that the map leaves out. |

## Apps and Packages

An **app** is started or deployed on its own. It holds entry points, the translation between a transport and a service, and logic that only it uses. A **package** is source that others import. It has no process of its own.

Create a package only for one of these reasons, and name it in the pull request.

1. Two or more apps or packages import the code today.
2. It keeps a vendor library, a framework, unsafe code or platform calls out of a layer that must not have them.
3. It runs under another constraint, such as in the browser, as WebAssembly, on a phone or with another toolchain or lockfile.
4. It holds rules or a protocol without input and output that a server and a client both run.

Extend an existing package when the new code serves the same capability, needs the same kind of dependency and has the same consumers. Move code to a shared package when the second consumer appears, not before. Merge a package back when its reason is gone. Reorganize in a change of its own, without new behavior.

| Rule | Fails when |
| --- | --- |
| **ARC-04** A new package has one of the four reasons. | Nobody can name the second consumer, the isolated dependency or the constraint. |
| **ARC-05** No package imports an app, and no app imports another app. Tests that run two programs together may. | The boundary check allows it, or the import exists. |
| **ARC-06** A package arrives with its boundary rule, its tests and its line in the package map. | One of them is missing. |
| **ARC-07** Import another package through its public entry point, which lists its exports by name. Heavy or build-only code gets an entry point of its own. | Code reaches into another package's folders, an entry point uses a wildcard export, or a client loads server code through a shared entry point. |
| **ARC-08** Group adapters by capability, with vendors as files inside. A second package for the same port needs a different set of libraries or consumers. | A package exists for each vendor although all implement one port. |

## Place the Code

| Layer | Holds | Must not hold |
| --- | --- | --- |
| `packages/core` | Entities, rules, services, typed errors and the interfaces for what a service needs from outside (ports) | Web, database and vendor libraries, environment reads, response shapes |
| `packages/domain` | Rules that clients share with the server, without any input or output | Clocks, random values, storage, network |
| `packages/contracts` | Request and response shapes and route paths | Services, repositories, secrets |
| `packages/database` | SQL, migrations and repository implementations | Business decisions, response shapes |
| An adapter package | One outside capability, such as mail, files, push or a provider. It translates and validates what comes back | Business rules, wiring |
| `packages/middleware` | Error mapping, sign-in guards and request logs shared by servers | Database access, business rules |
| `apps/*` | Entry points, routes, jobs and screens | Repositories built inside a handler, rules that another transport needs too |
| Composition root | Reading the configuration, creating adapters and passing them into services | Business rules |

The composition root stays in the server app while there is one server. Move it to a package of its own when a second program builds the same services.

Take the first row that fits.

| Question | Place |
| --- | --- |
| Is it true whatever the transport, storage and vendor? | Core, in the domain that owns the record |
| Does it protect the state of one record? | A method of that entity |
| Does it load, check permission, save and notify? | A service |
| Is it a calculation that the client also needs? | The domain package |
| Is it the shape of a request, a response or a path? | Contracts |
| Does it translate a transport into a service call? | The app |
| Does it translate a port into one vendor's library? | An adapter package |
| Does it choose an implementation or read a setting? | The composition root |
| Is it a decision with rejected options? | A decision record |

| Rule | Fails when |
| --- | --- |
| **ARC-09** Handlers translate and do not decide. They read validated input, call one service and map the result. | A route, command or component builds a repository, runs a query, compares roles or repeats a rule that the domain has. |
| **ARC-10** A service checks permission before it reads or writes, with the caller as its first argument. | A public service method for user data takes no caller, and no comment says why. |

## Keep the Core Closed

The core's manifest is an approved list. Every new entry is a design change, including an optional one, one behind a feature and one that only test fixtures use.

1. Name what the core needs in domain words, such as "store this file" or "tell whether this account has a key".
2. Reuse the standard library or a dependency that is already approved. If neither fits, write a port in the core that uses only domain types, implement it in an adapter package and pass it in at the composition root.
3. If the core truly needs a pure library, such as a parser or a date type, ask the owner first. Name the library, why a port does not fit and what it brings along. Continue with other work while you wait.
4. After the owner approves, add it to the manifest and to the approved list in the same change. Say in the pull request that the owner approved it.

These never enter a core or domain package, whatever the reason.

- Web, database and HTTP client libraries, such as `axum`, `tower`, `hyper`, `sqlx`, `reqwest`, Hono and Drizzle
- RSAuth, provider SDKs, API schema libraries such as `utoipa` and log subscribers
- The project's own database, contracts, middleware, logger, adapter and app packages
- File, network and process access of the runtime

Keep async runtimes such as `tokio` out of new core code. Some existing cores use its locks and timers. Never widen that use.

| Rule | Fails when |
| --- | --- |
| **ARC-11** A core or domain package has no infrastructure, directly or through another package. Everything else it uses is on the approved list. | The manifest holds something that is not approved, or the dependency tree of the core contains a library from the list above. |
| **ARC-12** The core and the domain package get the time, new ids and random bytes from the caller or a port. | An entity, rule or service reads the clock or creates an id itself. |
| **ARC-13** A port exists only for something outside the core. | An interface has one implementation and it lives in the core too. |

### Learn From a Real Mistake

An agent needed encrypted records for tests in Taskies. It added this to the core.

```toml
[features]
testing = ["dep:rsauth"]

[dependencies]
rsauth = { workspace = true, features = ["vault"], optional = true }
```

The dependency was optional and only for fixtures, and the check passed because `rsauth` was missing from its list of forbidden crates. It still tied the core to an authentication library. The fixtures belong in `taskies-crypto`, the crate that already wraps RSAuth. The core's `testing` feature turns on that crate's own `testing` feature.

## Model the Domain

| Rule | Fails when |
| --- | --- |
| **ARC-14** One command changes one aggregate in one transaction. An aggregate is a record with the parts that must change together to keep a rule. | A transaction writes unrelated records and the change does not say why. |
| **ARC-15** A record refers to another one by its id. A repository exists for each aggregate and not for each table. | A domain type holds a whole other aggregate, or a repository serves only a child table. |
| **ARC-16** Ids, money, durations and other values with rules have their own types, checked when they are created. | Two ids of different records are both plain strings in one parameter list, or a flag or number has a second meaning, such as zero for "no limit". |
| **ARC-17** One concept has one word in code, routes and documents. | Two names exist for the same thing, or one name means two things. |
| **ARC-18** Domains depend on each other in one direction, and shared code depends on no domain. | Two domains import each other. |

## Same Place Everywhere

A person who knows one repository finds the same things in the same place in the next one. Use these names for new code. Do not move existing files only to match them.

| Folder | Holds |
| --- | --- |
| `apps/api`, `apps/web` | The server and the web app |
| `apps/apk`, `apps/dca` | The Android and desktop shells |
| `apps/agent`, `apps/mcp` | A program without a screen, and a server for AI tools |
| `packages/core`, `packages/domain`, `packages/contracts`, `packages/database`, `packages/middleware`, `packages/logger` | The layers above |
| `packages/client`, `packages/crypto`, `packages/native` | The record engine of the clients, encryption, and code that the shells share |
| `packages/core/src/domains/<name>/` | `entities`, `repositories` and `services` of one domain |
| `packages/database/src/repositories/<name>/` | The storage of the domain with the same name |
| `docs/adr` | Decision records |

| Rule | Fails when |
| --- | --- |
| **ARC-19** A new part sits where the table, the [Rust template](https://github.com/atb00ker/template-rust-init) or its sibling in the repository would put it. | A reader who knows the sibling would look somewhere else first. |

## Prove the Boundaries

- Run the boundary check of the repository, such as `pnpm boundaries`, or `node scripts/boundaries.mjs` where that script is missing. CI runs it too. An `approved-only` rule lists everything a core or domain package may depend on, so an unknown one fails. Each [stack](SKILL.md#pick-the-stack) names its tool.
- Treat a failure as a sign that the code is in the wrong layer. Move the code. Never add an entry to `only`, remove one from `to`, lower the severity or move a dependency to another table to get a green check.
- In a review, read every changed manifest and boundary file. Reject a core dependency without the owner's approval. The check skips dev-dependencies and sees only direct ones, so read those and the dependency tree yourself.
- Prove that a new rule can fail. Plant one forbidden import, watch the check name the rule, and remove it. A tool that cannot resolve the project's import aliases passes everything.
- When a project with a core has no `approved-only` rule, take the script and the rule from the [template](https://github.com/atb00ker/template-rust-init/blob/main/boundaries.config.mjs). In other languages, enforce the same direction with the tool that the stack names.
