# Performance

These checks turn "as fast as possible" into answers of yes or no. Follow them while writing code, and check them in a review. Performance is done when every check that applies passes. Nobody asks for more speed after that without a measurement that fails one of them.

Each check says how it is decided.

- **Tool** means that a command or search decides, or lists the places to look at.
- **Read** means that a reader answers the question in the check.
- **Measure** means that a run decides. Use a release build, realistic data and three runs, and take the middle one.

## Database

| Check | Decided by | Fails when |
| --- | --- | --- |
| **DB-01** The number of queries does not grow with the number of rows. | Tool, [below](#find-queries-in-loops), or count the statements of one request with 1 and with 50 rows | A query runs once for each item, and one query with `= ANY($1)`, a join or a batch could do it. |
| **DB-02** Many rows are written with one statement for each batch. | Read | An insert or update stands in a loop whose length is not a small constant. |
| **DB-03** Every result has a limit, in the query or by an enforced rule. | Read every query without `LIMIT` | Nobody can name the largest number of rows and what enforces it. |
| **DB-04** Lists that grow with time page by a key such as `(created_at, id)`. | Search for `OFFSET` and `.offset(` | A log, feed or history skips rows with an offset. |
| **DB-05** Every foreign key has an index that starts with its columns. | Tool, [below](#find-foreign-keys-without-an-index) | The query lists a key without a written reason, such as a small table whose parents are never deleted. Tables that a library owns do not count. |
| **DB-06** The connections of the application have a statement timeout that is shorter than the request deadline. | Search for `statement_timeout` | Only a read-only role has one, or none at all. PostgreSQL keeps working on a query after the server dropped the request, and the connection stays taken. |
| **DB-07** Waiting for a connection ends after at most 5 seconds, and well before the request deadline. | Read the pool settings | Both limits are equal, so a full pool looks like a slow request. |
| **DB-08** Independent reads run in parallel outside a transaction. One request uses at most half of the pool. | Read | Two reads wait for each other without a reason, or one request can take every connection. |
| **DB-09** A transaction holds only what must see the same state as the write. | Read | A read inside it could run before it. |
| **DB-10** A request that changes nothing takes no exclusive lock. | Search for `advisory`, `FOR UPDATE` and `FOR SHARE` | Reads of one account wait for each other. |
| **DB-11** Queries on tables that grow use an index. | Measure with `EXPLAIN (ANALYZE, BUFFERS)` on the data of the baseline | A sequential scan or a filter reads far more rows than it returns. |

## Servers

| Check | Decided by | Fails when |
| --- | --- | --- |
| **SRV-01** Work that blocks or needs the CPU for long leaves the event loop or the async executor. | Search async code for `std::fs`, `thread::sleep`, password hashes, images and archives, and Node code for calls that end in `Sync` | A hit can run while the server answers requests and is not in `spawn_blocking`, a pool or a worker. |
| **SRV-02** Work that needs much memory or CPU has its own small limit, near the number of cores, and answers 429 or 503 at once when it is full. | Read, then measure the peak memory | Every request may start a password hash, an image or a document at the same time. |
| **SRV-03** Files and large bodies are streamed. | Read | A path holds a whole upload or download in memory without a small, named limit. |
| **SRV-04** Calls to other systems share one client, with a limit for connecting and one for the whole call or for silence. | Search for new clients and `fetch(` | A slow provider can hold a request forever, or a client is built for each call. |
| **SRV-05** Time limits fit together. The client waits at least as long as the server, and the server at least as long as the statement timeout. | Read the three settings | Work goes on for a caller that has left. |
| **SRV-06** Maps, queues and channels that live long have a size limit and an expiry. | Search for `Mutex<HashMap`, `unbounded` and module level `new Map(` | Strangers can add entries that nothing removes. |
| **SRV-07** Parallel work over a list has a cap. | Search for `Promise.all` or `join_all` over a mapped list | The list can be long and nothing limits it. |
| **SRV-08** JSON answers above 1 KB are compressed, by the server or by a proxy that the deployment guide requires. | Tool, `curl` with `Accept-Encoding: gzip, br` | Neither does it. Streams, media, encrypted records and answers that mix a secret with text from the caller are left out. |
| **SRV-09** Static files are compressed when they are built. Names with a hash are cached for a year, and the page is not cached. | Tool, `curl` on the main script and on the page | The main script comes without `Content-Encoding`, or a header is missing. |

## Web Apps

| Check | Decided by | Fails when |
| --- | --- | --- |
| **WEB-01** The scripts that `index.html` names have at most 200 KB together after gzip. | Tool, [below](#measure-the-first-load) | A new app is above the limit, or an existing one grew by more than 5% without a reason in the pull request. |
| **WEB-02** Pages after the first screen load on demand. Charts, PDF, editors, cryptography and SDKs always do. | Search for `lazy(` and `import(` | WEB-01 fails and pages load at the start, or a library that one page or button needs is part of the first load. |
| **WEB-03** The service worker stores at most 2 MB in advance, without help images and documents. | Tool, add up the list of the build | It is above the limit. |
| **WEB-04** A screen that polls sends at most 10 requests a minute. The number does not grow with the data, and it is zero while the page is hidden. | Search for `refetchInterval` and `setInterval` | One of the three does not hold. |
| **WEB-05** A list that can pass 200 rows is paged, virtual or uses `content-visibility`. | Read, then measure one edit with the largest data | Every row is in the page, or one edit takes more than 50 ms. |
| **WEB-06** When one record changes, its row renders and not the whole list. | Read, or the React profiler | Every row reads the whole store. |

[React](stacks/REACT.md) covers canceled requests and the use of `memo`.

## Flutter and Tauri

| Check | Decided by | Fails when |
| --- | --- | --- |
| **APP-01** A list that can grow is built lazily. | Search for `ListView(` and `children: rows` | Rows from a server or database stand in a `Column` or in the `children` of a `ListView`. |
| **APP-02** Pictures are decoded near the size at which they are shown. | Search for `Image.memory` and `Image.network` | `cacheWidth` or `cacheHeight` is missing on a large picture. |
| **APP-03** Work longer than a frame leaves the main isolate, such as parsing JSON above 100 KB. | Read | It runs on the main isolate of a phone app. Browsers have no isolates, so keep answers small there. |
| **APP-04** `Opacity` and clips do not stand in rows of a list or in animations. | Search for `Opacity(` and `Clip` | One does, and a color with alpha or `AnimatedOpacity` would do the same. |
| **APP-05** Scrolling 1,000 rows on a real phone in profile mode drops no frame. | Measure with `flutter drive --profile` and a timeline summary | A frame takes more than 16 ms. Say so when no phone was available. |
| **APP-06** The page and the shell exchange raw bytes for files and only changed records for data. | Read, with TAURI-05 and TAURI-08 | A change of one record sends all of them. |

## Builds

| Check | Decided by | Fails when |
| --- | --- | --- |
| **BLD-01** The release profile of a program states `lto`, `codegen-units` and `strip`. New Rust servers use `lto = "thin"`, `codegen-units = 1` and `strip = true`. | Read `[profile.release]` | A value is missing and no comment says why. |
| **BLD-02** A server that turns panics into error answers does not build with `panic = "abort"`. | Read `[profile.release]` | One failed request ends the program for everybody. |
| **BLD-03** The final image holds the program, its web files and certificates. | Tool, `docker image inspect -f '{{.Size}}' <image>` | It has a shell, a package manager or more than 5 MB besides them. |
| **BLD-04** CI prints the size of the program, the first load and the image, and stops above a budget. | Read the workflow | A project that ships releases has no such step. |

## Targets

These limits come from the [performance baseline](../../shared/BASELINE.md) of the existing programs. Most programs already meet each one. The baseline is one run on one machine, so a miss asks for an explanation in the issue or pull request. It does not block a release by itself. Measure with the baseline scripts and never with a debug build.

| Target | Limit | Met by |
| --- | --- | ---: |
| **TGT-01** Memory of an idle server | 25 MB | 18 of 19 |
| **TGT-02** Growth of its memory under heavy use | 16 MB | 15 of 19 |
| **TGT-03** Memory ten seconds after heavy use, above idle | 6 MB | 16 of 19 |
| **TGT-04** CPU of an idle server | 0.1% | 19 of 19 |
| **TGT-05** Start of a server | 150 ms, and 300 ms the first time | 19 of 19 |
| **TGT-06** Size of the server program | 35 MB | 17 of 19 |
| **TGT-07** Requests per second at 32 connections | At least 100 | 17 of 19 |
| **TGT-08** CPU of the server for one request | 5 ms | 13 of 19 |
| **TGT-09** Slowest 1% at 32 connections | 200 ms | 14 of 19 |
| **TGT-10** Largest JSON answer of one page | 256 KB | 16 of the 18 with JSON answers |
| **TGT-11** Own process of a desktop app at the first screen | 105 MB | 12 of 12 |
| **TGT-12** Window of a desktop app | 300 ms | 11 of 12 |
| **TGT-13** CPU of an idle desktop app | 0.5% | 10 of 12 |
| **TGT-14** Package of a desktop app | 10 MB | 10 of 12 |
| **TGT-15** Memory of an agent or MCP server while it waits | 6 MB | 5 of 5 |

A program that does heavy work on purpose, such as hashing passwords or sending large files, writes down its own number and the reason.

When a change touches a hot path, compare the program with its own earlier result on the same machine. Explain a growth of more than 10% and 2 MB in memory, more than 15% in CPU for one request, or more than 20 ms at the start.

## Commands

### Find Queries in Loops

For TypeScript, turn on `performance/noAwaitInLoops` in `biome.json`, or run it once with `pnpm biome lint --only=performance/noAwaitInLoops .`. For Rust, list awaited calls inside `for` loops. The script needs code formatted by `rustfmt`. It misses `while` loops and closures.

```bash
git ls-files '*.rs' | grep -v test | xargs awk '
  FNR == 1 { inside = 0 }
  /^ *for .* in .*\{ *$/ { match($0, /^ */); indent = RLENGTH; inside = 1 }
  inside && /\.await/ { print FILENAME ":" FNR ": " $0 }
  inside { match($0, /^ */); if ($0 ~ /^ *}/ && RLENGTH == indent) inside = 0 }'
```

Both only list places to read. A loop over a stream, over pages or over steps that must follow each other is fine.

### Find Foreign Keys Without an Index

Run this with `psql -At` on a disposable database after all migrations. A partial index does not count, so check whether it covers the case.

```sql
SELECT c.conrelid::regclass, c.conname
FROM pg_constraint c
WHERE c.contype = 'f' AND c.conparentid = 0
  AND NOT EXISTS (
    SELECT 1 FROM pg_index i
    WHERE i.indrelid = c.conrelid AND i.indpred IS NULL
      AND (i.indkey::int2[])[0:cardinality(c.conkey) - 1] @> c.conkey)
ORDER BY 1, 2;
```

### Measure the First Load

Run this in the folder of the production build.

```bash
grep -oE '(src|href)="[^"]+\.js"' index.html | cut -d'"' -f2 | sed 's#^/##' | sort -u |
  while read -r file; do gzip -9 -c "$file"; done | wc -c
```
