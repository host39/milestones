# Milestones Delivery Plan

Deliver a self-hosted personal planning application with a mandatory Rust API and one shared interface for the browser and Tauri clients. A user should be able to plan work across projects, move between Milestones and Taskies, and recover their data from a backup. The main roadmap is [#2](https://github.com/host39/milestones/issues/2). The issue bodies and their linked decisions define acceptance for each ticket.

## Starting Point

The PostgreSQL API uses [RSAuth](./adr/005-authentication-with-rsauth.md) sessions and enforces ownership across the planning hierarchy, counts and progress, labels, assignments, dependencies and task and subtask files. The core baseline is covered by Rust and repository tests, authenticated PostgreSQL integration tests and Bruno smoke tests. [OpenAPI documentation](./openapi.md)

The shared browser and Tauri workspace uses local sample data. Table, Kanban and Roadmap share the sample task state, with Chromium coverage for drag, resize, touch and keyboard flows. Native CI builds Linux packages and an Android debug APK and checks iOS compilation. Authenticated client persistence, live device sync and the platform gates below remain delivery work.

[Taskies](https://github.com/host39/taskies) is the reference for repository structure, app bootstrap, locally bundled assets, shared React and Tauri UI, API contracts, portable backups, provider configuration and native verification. Reuse its conventions and the existing RustInit boundaries. Preserve the Milestones hierarchy, API requirement, design and brand.

## How to Ship

1. Select one issue at a time from the order below. Read its body, comments, linked decisions, `CLAUDE.md`, and the applicable repo rules, skills, and hooks. Compare each acceptance item to `main` before writing code.
2. Establish the data model and invariants before the adapter and UI. Keep core rules independent of HTTP and SQL. Add contracts from the Rust source of truth and regenerate TypeScript bindings when API shapes change.
3. Test behavior in its normal entry points. Cover the success path, meaningful invalid input, and the failure or retry paths introduced by the change. Use automated rule tests for the domain, real database integration tests for persistence and authorization, and browser or native smoke tests for user flows.
4. Run `make check` and the applicable database, platform and contract checks locally against the exact patch before pushing. Use a focused PR per issue or independently verifiable slice. Merge after required CI passes. Verify the exact change is on `main`, close issues when their full acceptance checks pass, and delete verified merged feature branches. Preserve `main`.
5. Batch the necessary documentation after the code and tests pass. Record completed acceptance and remaining dependencies on this plan or the relevant issue. If a ticket needs an external contract, secret, distribution account, or unresolved product decision, build the independently testable work, record the specific blocker, and resume other ready tickets.

## Foundation

The order shows when to start work. An issue can have a merged slice and still await verification through a later dependency. The authenticated PostgreSQL core API enables the scaffold smoke checks in #3 and the persistent web client in #8. Return to #4 and #5 as their remaining model, transport and deployment requirements land.

| Order | Issue | Work | Verification Required to Close |
| --- | --- | --- | --- |
| 1 | [#23](https://github.com/host39/milestones/issues/23) Product Documents | Publish the complete idea and requirements and map them to tickets and behavior. | Both files exist, mapping covers every requirement, Markdown and CI pass. |
| 2 | [#33](https://github.com/host39/milestones/issues/33) Security Documentation | Document assets, actors, trust boundaries, threat mitigations and the reporting policy. Reconcile the threat model with verified code in each documentation batch. | Review every entry point, data at rest, sessions and third-party sign-in. Match each gap to a ticket. |
| 3 | [#24](https://github.com/host39/milestones/issues/24) Hierarchy | Implement the goals, projects, tasks and single-level subtasks rule set and completion transitions. Use it in the product flows as persistence lands. | A Health goal fixture exercises all four levels. Empty projects stay open, completed work closes a project, and new work reopens it. Goals report separate status counts. |
| 4 | [#4](https://github.com/host39/milestones/issues/4) Core Model | Follow the [core model slices](#core-model-slices) for planning fields, revisions and deletion, relationships, persistence and API verification. | Core invariants, date and cycle validation, repository tests on both databases, and owner-scoped CRUD integration through #5. |
| 5 | [#5](https://github.com/host39/milestones/issues/5) Backend API | Wire rsauth and owner-scoped services into axum. Expose OpenAPI and a generated client, scoped tokens, attachment handling, revisions and live updates. Replace production sample storage with authenticated API state. | Test sign-in, expired and out-of-scope tokens, stale revisions, replay, cross-client updates, attachment cleanup and OpenAPI on both databases. Include the container gate in #36. |
| 6 | [#3](https://github.com/host39/milestones/issues/3) Scaffold Acceptance | Finish the minimal API and client smoke criteria after #24 and #5. Consolidate license and notice according to #3 and the template terms. | Fresh setup docs work, browser and Android exercise the same minimal data flow, CI and dependency audits are green. |
| 7 | [#31](https://github.com/host39/milestones/issues/31) Activity History | Store append-only item changes in the same transaction, with actor and field differences. Present paged history in API and item details. | Create, update and delete tests for each entity and each supported actor. |
| 8 | [#32](https://github.com/host39/milestones/issues/32) Authentication Limits | Integrate database-backed rate limits and lockout with rsauth. Document environment settings. | Verify account and address counters, expiration, successful reset, generic responses, and multiple workers. |
| 9 | [#34](https://github.com/host39/milestones/issues/34) Security Audit Log | Record authentication, credential, access and backup events and expose admin-only filtering and retention. | Each event is exercised as its producing feature lands. Test role isolation and secret redaction. |
| 10 | [#35](https://github.com/host39/milestones/issues/35) Job Runner | Implement persisted in-process schedules, exclusive claims, backoff, and admin job status. Connect backup jobs when #13 lands. | Verify scheduling, retries, restart recovery and competing workers. |
| 11 | [#36](https://github.com/host39/milestones/issues/36) Deployment | Build the combined web and API image as a non-root runtime. Document PostgreSQL and SQLite Compose examples and operator workflows. | CI builds the image and smoke-tests both configurations. Verify first start and backup and upgrade docs. |

### Core Model Slices

The [data model](./product/data-model.md) records the #24 hierarchy and the proposed field mapping for Taskies. The PostgreSQL API tests exercise planning CRUD, project completion and reopening, goal counts and rejection of children under subtasks. Persisting Taskies link state and remote fields, and verifying round trips, depend on the shared sync contract. [Core Model #4](https://github.com/host39/milestones/issues/4) · [Taskies Sync #14](https://github.com/host39/milestones/issues/14)

| Slice | Merge Gate |
| --- | --- |
| Planning Fields and Schedules | Test goal and project presentation, goal order, project archive and restoration, optional dates and valid date ranges, and shared task and subtask planning fields. Check optional estimate points and tracked minutes separately. Retest #24 completion transitions, goal counts and leaf subtask progress. |
| Revisions and Deletion | Test UUIDv7 identity, timestamps, revisions, stale updates and tombstones. Verify that archive and deletion keep their distinct behavior. Record where external link identities, last seen remote sequence and remote-only fields will persist. |
| Relationships and Remaining Model Fields | Test project-scoped and shared labels, dependency edges and rejection of self-links and cycles. Exercise real task and subtask uploads, downloads, renames and deletion cleanup. Track goal attachments, object storage, resumable uploads and quotas in [#5](https://github.com/host39/milestones/issues/5). Track recurrence, activity history, custom fields and persisted views against their dependent issues. |
| PostgreSQL and SQLite Repositories | Apply migrations and exercise equivalent create, read, update and delete behavior on both engines, including owner scoping and persistence of relationships, revisions and deletion markers. SQLite repository tests can land before authenticated SQLite deployment. rsauth currently supplies a PostgreSQL adapter. [Authentication ADR](./adr/005-authentication-with-rsauth.md) |
| API and Closure | Through [#5](https://github.com/host39/milestones/issues/5), demonstrate owner-scoped CRUD for all four hierarchy levels with labels, dependencies and attachments. Verify completion and reopening, all three goal counts, and rejection of a child under a subtask through the API. Keep authenticated SQLite deployment on #5 until its rsauth dependency is resolved. Verify the model documentation and Taskies field mapping. The live two-way sync and its round-trip tests are tracked in [#14](https://github.com/host39/milestones/issues/14). |

## Planning Experience

Start #8 after the authenticated backend slice. Revisit its sign-in, live updates, and full Table, Board and Gantt acceptance after #9 through #12. Verify #9 filter parity when #16 can exercise the same grammar. Verify #12 Taskies reflection when #14 ships.

| Order | Issue | Work | Verification Required to Close |
| --- | --- | --- | --- |
| 12 | [#8](https://github.com/host39/milestones/issues/8) Web and PWA | Connect the app to authenticated shared data. Add install metadata, a safe offline cache and live refresh. | Verify sign-in, hierarchy, views and two-session updates. Check installability on supported browsers, cache isolation, and a shared web and Android offline policy. |
| 13 | [#9](https://github.com/host39/milestones/issues/9) Saved Views and Search | Persist view layout and display options. Add bulk edits, grouping, sums and query grammar parity across clients. | Saved views survive fresh sessions, and the same filter yields the same records via app, API and MCP. |
| 14 | [#27](https://github.com/host39/milestones/issues/27) Cross-Project Planning | Compare selected projects with a shared table, board and timeline. Keep undated work visible. | E2E fixture includes overlapping and undated work from multiple projects. Complete after the Board and Gantt layout slices. |
| 15 | [#10](https://github.com/host39/milestones/issues/10) Fields and Iterations | Add typed custom values and iteration generation with breaks. Share access and validation across edits and views. | Exercise all five field types and date/iteration edge cases in both persistence and UI. |
| 16 | [#11](https://github.com/host39/milestones/issues/11) Kanban | Extend the shipped drag flow to custom columns, swimlanes, WIP settings and persisted order. | Check pointer, touch and keyboard moves, undo, multi-client state, and large boards. |
| 17 | [#12](https://github.com/host39/milestones/issues/12) Gantt | Extend the shipped timeline editing with summary bars, dependency creation, grouping and export. | Check zoom, drag, resize, dependencies, warnings, export and rendering at scale. Confirm Taskies reflection with #14. |
| 18 | [#13](https://github.com/host39/milestones/issues/13) Backup and Restore | Implement portable ZIP exports, optional authenticated encryption and validated atomic restore. | Round trip full data and attachments. Test malformed inputs, wrong passwords, cancellation and database rollback. Exercise web and Android. |

## Clients, Integrations and Release

| Order | Issue | Work | Verification Required to Close |
| --- | --- | --- | --- |
| 19 | [#14](https://github.com/host39/milestones/issues/14) Taskies Sync | Follow the contract in [Taskies #148](https://github.com/host39/taskies/issues/148). Coordinate Taskies counterparts #128 and #149. Sync linked projects and individual tasks or subtasks. | Verify create, edit, complete and delete both ways, preserved fields and parent context, replay, conflict handling, and no duplicate records. |
| 20 | [#26](https://github.com/host39/milestones/issues/26) Recurring Work | Read recurrence and completion summaries from the agreed source. Add optional Habits links. | A completed gym visit updates the next date and count once. Check replay and unlinked operation. |
| 21 | [#15](https://github.com/host39/milestones/issues/15) Android | Ship the shared UI through Tauri 2 with server connection, secure sessions, touch interactions and Android signing. | Device or emulator smoke for sign-in, views and live sync. Produce a signed APK through CI and verify the GitHub Release asset with configured credentials. |
| 22 | [#16](https://github.com/host39/milestones/issues/16) MCP | Build one permissions-aware tool layer and expose it through Streamable HTTP, OAuth and scoped tokens. | Exercise authorized, read-only and denied operations using MCP clients. Verify audit entries and tool coverage. |
| 23 | [#17](https://github.com/host39/milestones/issues/17) Assistant | Use the shared tools with supported user-configured providers, encrypted credentials and confirmation for changes. | Test provider failures, secret redaction, approval, undo and web and Android flows. |
| 24 | [#18](https://github.com/host39/milestones/issues/18) Authelia | Implement optional OIDC and trusted proxy forward-auth for the web, plus native and MCP sign-in. | Verify configured and unconfigured modes, issuer and redirect handling, and untrusted proxy requests. |
| 25 | [#19](https://github.com/host39/milestones/issues/19) Sharing | Implement invitations, project membership, roles, assignments and comments. | Check every role and every resource boundary across all applicable clients. |
| 26 | [#20](https://github.com/host39/milestones/issues/20) Insights | Add filterable burn-up and current-state charts and dated-project progress. | Verify calculations on empty, partial and complete histories and check browser and Android rendering. |
| 27 | [#39](https://github.com/host39/milestones/issues/39) Design Branch Cleanup | Update #7 to reference the shipped UI and remove the temporary design branch after the frontend MVP passes. | Confirm #7 and #8 acceptance and that no open work still depends on that branch before deleting it. |

## Ongoing Acceptance

- [ ] [#6](https://github.com/host39/milestones/issues/6) Security is part of every change. Reconcile endpoint authorization, encrypted secrets, dependency checks and static analysis before closure.
- [ ] [#7](https://github.com/host39/milestones/issues/7) Compare the real UI with the design guide on desktop and mobile throughout. Verify creation, field editing, views, keyboard navigation, touch and axe before closing.
- [ ] [#2](https://github.com/host39/milestones/issues/2) Close the roadmap after delivery evidence is complete and any remaining external release dependencies are resolved.

### Platform Gates

| Target | Gate |
| --- | --- |
| Browser and PWA | Production build, desktop and mobile Playwright and axe, authenticated API smoke, install and offline verification |
| Android | Tauri build and touch workflows in CI plus a device or emulator smoke, then signed APK verification |
| Linux Desktop | Tauri native checks, package build, and packaged app smoke |
| iOS | macOS-hosted compile and simulator checks, then signing and distribution using the configured Apple account |
| macOS and Windows Desktop | Platform builds and packaged app smoke before claiming support for distributed binaries |

## How to Resume

Check `main`, current PRs and [the open issue list](https://github.com/host39/milestones/issues). Start with the earliest ready slice. Revisit any ticket whose remaining acceptance depended on the slice just shipped. Keep each cross-ticket blocker visible and revisit it when the prerequisite lands.
