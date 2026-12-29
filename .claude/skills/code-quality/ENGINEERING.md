# Engineering

These rules say how the parts work together and how they fail. [Architecture](ARCHITECTURE.md) says where they belong. Trace new behavior from the entry point through the storage and back to every client. The numbers let a review name a rule.

For projects from the Rust template, read the target's workspace guide and its path rules first. The [template's guide](https://github.com/atb00ker/template-rust-init/blob/main/CLAUDE.md#workspace) maps the layers and commands. Respect the target's own implementation where it has diverged.

## Contracts and Edges

| Rule | Fails when |
| --- | --- |
| **ENG-01** Each request and response has one schema. The server validates with it, the client parses with it, and the types come from it. | A client casts a response, or a type is written by hand next to a schema or generated binding that already has it. |
| **ENG-02** A contract change updates every producer, consumer, binding and test in the same change. | Generated files drift, or a message between two programs is defined twice without a shared fixture. |
| **ENG-03** Input is checked at the edge, with a maximum for every text, list and body. | A field has no limit. The [security checks](../security-check/CHECKS.md#input-and-resources) hold the details. |
| **ENG-04** Each route documents its sign-in, status codes, validation and paging. One place maps errors to statuses, also for validation errors. | A route can return a status that its document leaves out, or two errors have different shapes. |
| **ENG-05** Responses name their fields. | A handler returns or spreads a database row or an entity. |
| **ENG-06** Paged results end their sort with a unique column. | Two rows with the same sort value can swap pages. |

## Data

The owner wants data to survive changes, failures, retries and restores. Nothing disappears without being asked for.

| Rule | Fails when |
| --- | --- |
| **DAT-01** A read that decides a write runs in the same transaction or under the same lock. | Two requests at once can both pass the check. |
| **DAT-02** An edit names the version it started from, and a stale one is refused. | The last writer silently removes another person's change. |
| **DAT-03** A record and everything that must match it, such as links, history and counters, are saved together or not at all. | The second write can fail after the first one was saved, and nothing repairs it. |
| **DAT-04** Rules such as "at most one" also stand in the database, as a unique index, a foreign key or a check. | Only code protects them. |
| **DAT-05** Mail, push and calls to other systems start after the commit, from something that is stored. | A rollback leaves a message behind, or a failed delivery is lost without a trace. |
| **DAT-06** A file is stored before its row and removed after its row. | A failure in between leaves a row that points to nothing. |
| **DAT-07** A retried request does not create or change something twice. | Pressing save again after a lost answer makes a second record. |
| **DAT-08** Deleting one thing deletes only what the person was told. Cascades are named in the code and in the message. | A delete reaches records of another kind or another person without saying so. |
| **DAT-09** A job that removes or replaces many records compares the count with a limit before it writes. | An empty or partial answer from another system wipes good data. |
| **DAT-10** Unknown values from storage or a newer version are kept or refused. | They silently become a default and are saved over. |
| **DAT-11** Copying or comparing a record covers every field. | A field added later is lost, and neither the compiler nor a test notices. |
| **DAT-12** A backup can be restored, and a test proves it with real records and files. | Only the backup is tested. |

## Failures and Logs

| Rule | Fails when |
| --- | --- |
| **ENG-07** Partial writes, retries, cancellation and concurrent changes have a defined result at the normal entry point. | Nobody can say what the person sees and what is stored. |
| **ENG-08** An error has a readable sentence for people and a dotted key with the cause for logs. | People see a key, a command or an internal name, or the log has only the sentence. |
| **ENG-09** A catch handles the failure it expects and passes on the rest. | A network or permission error looks like "not found" or an empty list, or a silent catch has no reason. |
| **ENG-10** Code decides by error type or code. | It compares message text. |
| **ENG-11** Logs carry a request id and no secrets, personal data or bound values. | A log line shows one of them. |
| **ENG-12** Missing capabilities fail loudly. | A stand-in in a real program reports success without doing the work. |

## Configuration and Lifecycle

| Rule | Fails when |
| --- | --- |
| **ENG-13** Settings are read once at startup, checked there and passed on as typed values. | A package reads the environment on its own. |
| **ENG-14** A failed start can be tried again, and a failed job counts as failed. | A stored startup error stays until the process is replaced, or a worker reports success after an error. |
| **ENG-15** On shutdown a program stops taking requests before it closes its connections. | Open requests lose the database. |
| **ENG-16** A repeating job has a time limit, does not pile up and records its last failure. | A hanging run stops all later ones and nobody notices. |

## Size

A limit is a reason to look, not a defect by itself. Split when you can name two responsibilities. Leave it whole when there is only one.

| Rule | Fails when |
| --- | --- |
| **ENG-17** Look at functions above 50 lines, files above 300 lines without tests, and services or components with more than seven dependencies. | The part is above the limit, holds two responsibilities that can be named, and the change made it larger. |
| **ENG-18** Take at most three parameters, then pass an object or a struct with names. | The project's own function has more, two neighbors of the same type can be swapped, or a call shows a bare `true` beside other values. Handlers whose framework fills the parameters and setters with one value are fine. |

## Tests

[Run checks](../run-checks/SKILL.md) says which tests to run. These rules say what a good test is.

| Rule | Fails when |
| --- | --- |
| **TST-01** Test what a person or caller can observe, at the normal entry point, with a success and the failures that matter. | A test checks calls on a mock although the call is not the outcome, or only the good case exists. |
| **TST-02** A fixed defect gets a test that failed before the fix. | The fix has no test, or the test also passes without it. |
| **TST-03** A lookup that picks a branch is tested when it finds something and when it does not, with ids that differ. | A wrong argument would pass. |
| **TST-04** SQL runs against a real database in a test. | A query is only checked against a mock. |
| **TST-05** Every test file is collected by the runner, and ignored tests run somewhere. | The number of files on disk and in the runner's list differ. |
| **TST-06** Production code does not change only to make a test possible. | A public function, flag or branch exists for tests alone. Shared fakes behind a `testing` feature are fine. |

## Schema and Versions

[Compatibility](COMPATIBILITY.md) decides what may change, when migrations are fixed and when a version moves. Apply the target's column order, ownership constraints, indexes and explicit grants for the read-only role.
