# Area Checks

Checks for the [security review](SKILL.md). Read the sections the scope touches. Each item is one check. It passes when it is true for the code, the configuration or the test in scope. It fails when you can name a place where it is not true and what follows from it. The target's own decisions win where they are stricter. [Standards](STANDARDS.md) shows which public lists these areas cover.

## Accounts and Sessions

- Use the verified [RSAuth](https://github.com/atb00ker/rsauth) facade and matching web contracts. Use provider-supported sign-in methods, OPAQUE, session management, recovery, role checks, throttling and revocation. Treat missing capabilities as upstream dependencies and keep authentication code out of the application.
- For an application that uses RSAuth, run RSAuth's [integration review](https://github.com/atb00ker/rsauth/blob/main/docs/integration-review.md) with its script. It checks what the application does with sessions, tokens, roles and settings, which a review of RSAuth alone cannot cover.
- For the Rust template, follow the target's integration decision or the [starter's RSAuth integration rules](https://github.com/atb00ker/template-rust-init/blob/main/docs/adr/005-authentication-with-rsauth.md#integration-rules). Verify the actual guard, caller mapping and schema order with provider fakes and disposable PostgreSQL where applicable.
- Every route, stream and job that needs a caller sits behind the guard. List the routes that skip it and justify each one.
- Tokens come from a secure random source, are stored hashed, expire, rotate at sign-in and at a privilege change, and stop working after sign-out, a password change and an administrator's revocation.
- Check the caller again after a body arrived and before the effect, and from time to time during a long transfer. A held request must not act after its access ended.
- Sign-in, signup and recovery answer alike for a known and an unknown account, in content and in timing. Recovery and invitation links are single use, short lived and hashed at rest. Changing an email address or a second factor needs recent authentication.
- Throttle sign-in, recovery and code entry per account and per source. Check the first-administrator setup for a race and that the last administrator cannot be removed or demoted.
- For OpenID Connect and OAuth, verify state, PKCE, nonce, exact redirect addresses, issuer, audience, expiry and an explicit algorithm list. Reject tokens meant for another client.
- Verify HttpOnly, Secure and SameSite cookie settings, a narrow path and domain, and CSRF defenses on every state-changing request that a cookie authorizes. Keep session tokens out of addresses and logs.
- Device, service and API credentials are scoped, hashed at rest, revocable and separate from people's sessions.
- When the project checks a password itself, it follows [NIST SP 800-63B](https://pages.nist.gov/800-63-4/sp800-63b/authenticators). A password has at least 15 characters, or 8 beside a second factor, and may have at least 64. There are no rules about kinds of characters and no change by date, and a list of known passwords is refused.
- Making a credential that lasts asks for a recent sign-in. It is stored with the account that made it, and a password change shows it or ends it. Removing a connection ends its token at the server too.
- A change of a key, an owner or a role ends everything that the old one left behind, such as announced keys, open invitations, waiting actions and grants. A waiting action checks the right of its sender again when it runs.

## Access and Isolation

- Enforce access on the server for every operation. Hidden controls in a client grant nothing.
- Scope queries, parent and child references, exports, event streams, caches, bulk changes and background jobs to the authenticated account. An identifier from the client never selects a row by itself.
- Check each nested reference. A record the caller owns must not attach to, move into or read from a parent that belongs to someone else.
- Every operation that reads or changes private data, or needs a session or a role, has tests for the denied case, with another user, a revoked session, insufficient permissions and a signed-out caller. A missing one is a Medium finding. Protect private object existence with the same answer for a missing and a forbidden object.
- Bind request bodies to dedicated input types. Owner, role, tenant, status and audit fields come from the server, never from the body.
- A response carries no field that the caller may not read, such as a hash, another person's address or an internal flag. Fields that are [named one by one](../code-quality/ENGINEERING.md#contracts-and-edges) prevent most of this.
- Operations that send mail or invitations, create accounts or cost money have a limit for each account and each source.
- Deleting, replacing, restoring or converting something also ends its shares and invitations, and never sets its identifiers free for others.
- Role checks sit on the service or the guard for every administrative operation, including ones reachable through a second route, a batch endpoint or a tool.
- A check and the change that depends on it share one transaction or lock, such as for quotas, uniqueness, last-member rules and before the only other copy is deleted.

## Input and Resources

- Validate typed inputs at the edge and again where the domain depends on an invariant. Reject unknown fields where the contract is closed. Merge parsed objects only when `__proto__`, `constructor` and `prototype` are refused, and give decoders of binary formats a size limit.
- Bind every SQL value. Take sort columns, directions and table names from a fixed list. Escape wildcard characters in pattern matches.
- Run external programs with an argument list and no shell. Keep user input out of program names, flags, templates and format strings. Build no code from input, as `eval`, `new Function`, a timer that takes text or an `import()` of a path from the caller would.
- Enforce body, field, collection, page and nesting limits. Set deadlines, rate limits and concurrency limits on costly operations. Cover pagination and cancellation.
- Check arithmetic on sizes, counts and money for overflow and lossy casts. Treat a panic reachable from input, such as an unwrap, an index or a slice, as a denial of service. Review each `unsafe` block touched.
- A bad item in a batch costs only itself, and its sender learns about it. Every number has bounds before it is stored.
- Check the sender of everything that arrives without a person, such as a mail or a webhook, and keep a way to take out what it brought. An import says which rows it left out and what it removed.
- Count what a file grows to while it is unpacked, copied and drawn. A deadline that answers the request does not stop work on a blocking thread.
- Take a slot that all accounts share only after the body arrived. A query ends when its request ends, and one account cannot use every database connection.
- Dates from devices and imports can lie in the future. They never block a later change.
- A job for all accounts goes on after one account fails.
- One caller cannot take a resource that all share. Bound queues, buffers and streams for each caller, and give costly work the small limit of its own that the [performance checks](../code-quality/PERFORMANCE.md#servers) ask for.
- For files, verify the signature rather than the name or declared type. Resolve paths under a fixed root and reject traversal, absolute paths and symlinks. Bound archive entry count, expanded size and ratio. Enforce quotas and clean up after partial or repeated writes.
- Replace a file or a folder by preparing the new content beside it and swapping. A full disk, a client that leaves and a failed step keep the old content. Compare places by device and inode, because one place can have two names.
- Deleting a folder never enters a link, also over protocols that show links as folders. A copy is not readable for more accounts than its original.
- Limit the fields that one question may name and how many costly questions run at once. Count what callers may start and leave unfinished.
- Serve stored uploads as downloads with a fixed content type and `nosniff`. Neutralize formula characters in spreadsheet exports and line breaks in mail headers.
- Use a regular expression engine with linear time for patterns or input a caller controls.

## HTTP Surface

- Allow exact configured origins. Never combine a wildcard or a reflected origin with credentials. Check the origin on event streams and WebSocket upgrades.
- Trust forwarding headers only from configured proxies. Derive the client address, scheme and host from that configuration.
- Send a content security policy without inline script, with `object-src 'none'`, `base-uri 'self'` and `frame-ancestors 'none'` unless embedding is a feature. Send `Strict-Transport-Security`, `X-Content-Type-Options: nosniff`, a `Referrer-Policy` and `Cache-Control: no-store` on private responses. Use `same-origin` on pages with a form when the handler checks `Origin`, because browsers send `Origin: null` under `no-referrer`.
- Change state only on non-GET methods. Enforce the expected content type. Validate redirect targets against a fixed list.
- `HEAD`, `PROPFIND` and other methods that count as reading stop, finish and start nothing.
- When a device, a plugin or another server supplies an answer, the server itself sets the disposition, the cache lifetime and the redirect target, and passes on only a listed status.
- Where a network gets in without signing in, send `Cross-Origin-Resource-Policy`, so that other websites cannot show its files.
- Return client-safe messages. Keep stack traces, SQL, internal addresses and dependency versions in logs.
- Every route that the server answers stands in the API contract with its access rule, and nothing else answers without a session in production. Look at health, metrics, API documentation, debug routes, old versions and static files. Health answers reveal no configuration.

## Outbound Requests

- Find every destination a user or stored record can influence, such as provider addresses, webhooks, sync servers, tool servers, discovery documents and fetched links.
- Resolve the name, then check the resolved address before connecting, and connect to that address. Restrict private, loopback, link-local, multicast and cloud metadata targets unless explicitly configured. Apply the same check to every redirect or disable redirects.
- Allow only the expected schemes and ports. Use TLS 1.2 or later for everything that leaves the machine, and let no setting, sync client or native app that ships turn off the check of certificates. Set connect and total timeouts and a response size limit. Keep credentials for one destination off requests to another, including after a redirect.
- Bundle assets locally and prevent unrequested telemetry or external requests, including fonts, analytics, crash reports and update checks.

## Secrets and Cryptography

- Keep secrets in private operator configuration or supported secret storage. Preserve supplied values on setup. Sample files hold placeholders. Fail startup on a missing, default or weak secret. Keep secrets out of the arguments of commands, also in guides, because every account on the machine can see them.
- Use audited libraries and the platform's secure random source. Compare secrets in constant time. Use authenticated encryption with unique nonces and separate keys per purpose. Check key names, sizes and rotation against the target's decisions.
- Seal stored credentials for external services. Derive nothing security-relevant from predictable values such as timestamps or sequential identifiers.
- Keep logs, traces, errors, samples, test fixtures and build artifacts free of credentials, tokens, hashes and private data. Check what a failed request logs, including headers and bodies.
- Verify the actual sharing and sync contract. Keep end-to-end encrypted data within its intended boundary, including search indexes, previews, notifications, exports and backups. Preserve fields required by external protocols.
- In encrypted sharing the device decides who is let in and what a space is for. It checks each answer of the server against records that it sealed itself, and one unreadable space never closes the others.
- Keep credentials on a device in the key store of the platform, also for programs without a native shell. Check what a backup, an export and a deleted account leave behind, on servers and on devices.

## Logging and Errors

- Security events are logged as [structured events](../code-quality/ENGINEERING.md#failures-and-logs) with the time, the person, the source, the target and the result, and without secrets. These are sign-in and its failure, recovery, ended sessions and tokens, changed roles and permissions, refused access, actions of administrators and tool calls with side effects.
- An operator can see repeated failures in the logs or an administrator's page without reading code, such as many failed sign-ins, a job that keeps failing or refused tool calls. This needs no outside service.
- When a decision goes wrong, the answer is no. An error, a time limit, a missing value or an unknown state in sign-in, access, validation, cryptography or a limit never lets the caller through.
- Locks, slots and temporary files are released on every path, also after an error. A failed transaction rolls back.

## Web Client

- Render untrusted content as text. Sanitize any HTML or Markdown from users, sync peers or models with a maintained sanitizer before it reaches `dangerouslySetInnerHTML` or an equivalent. Allow only safe link schemes.
- Keep session tokens out of script-readable storage where the design uses cookies. Clear cached account data, in memory and in browser storage, on sign-out, on an account switch, and when a session expires or ends in another tab.
- A screen that asks for an approval shows every value, who asks and what is replaced, and the unique name beside a display name. A missing or old answer never looks like good news.
- Validate API responses against the shared contract before use. In a list with items from other people, leave out only the bad one and keep a way to remove it. Verify the sender's origin for `postMessage` and treat address parameters as untrusted.
- Scope the service worker and keep authenticated responses out of shared caches. Ship production builds without source maps that expose private code or embedded secrets. Every value in the bundle is public.

## Programs on a Device

- Treat every file, folder and link that another account can make or change as untrusted. Open without following links and without waiting, then check the opened file and cap its size. Use no fixed names in `/tmp`.
- Root never changes the owner or the mode of something below a folder that a service's account owns, above all in package scripts, which run again with each update.
- Give each started program a cap on its output and a time limit that also holds when it leaves a child behind.
- Keep a safety choice of the device's owner on the device, and refuse there what it forbids. The server may have been broken into.
- Waiting data belongs to the server it was collected for. A lost key or an unreadable file must not stop the program for good.
- Show what is in force now, read from the system, and not what was set last. Look again after a crash, a flush by another program and the start of another VPN app.
- Between an old and a new protection there is no moment without one. Save a state before the act that depends on it, and repeat a second step that failed.
- A time limit covers the whole exchange. Hold no lock while waiting for the network, and let no other account open the lock.
- A damaged settings file neither ends a protection nor blocks saving a good one.
- Delete local data only when it is certainly damaged, never because of a full disk or any other error, and keep changes that were not sent. Signing out also works with an expired session.
- Any user of the computer can answer at a local port. Prefer a socket in a private folder for helpers that send a token.
- A lock ends everything that is under way, such as sign-ins, tests and copies, and returns only when their secrets are wiped.
- Helpers end with their program. The next start finds and ends those that a crash left behind.
- Compare a file with the one that was read before writing over it. A small file beside the data never keeps out somebody with the right key.
- After a refused secret, wait for the person. Trying again on its own locks accounts.
- A stored secret goes only to the server that it was stored for. A changed address or trusted key asks first.
- A protection that does not work on this system says so where it is set, and not only in the log.

## Networks and Firewalls

- Treat every name, route, mask, gateway and DNS server from a network or a control server as untrusted. Check the whole value, because a line break starts a new setting in many files.
- Test a `/1` mask, two half routes, IPv6 alone, IPv6 that arrives later, a DNS server at `127.0.0.1` and a second VPN. What holds for IPv4 holds for IPv6.
- Decide where a device is by a key, over a connection that is bound to that network. Never decide by printed text or through a tunnel.
- A rule for an app holds for every way it can start and for its helper programs, or the screen says that it does not.
- Routes choose a way and block nothing. A tunnel that must hold needs a firewall rule that drops the rest, also for a program that binds to a network card or sets a mark, for IPv6 and for DNS to the local network.
- The block stands before the network and before the first program, also after a restart of the machine. Docker does not wait for a health check when it starts containers again.
- Routes from the WAN side never win over a tunnel. Allow the prefixes of the own local interfaces, and not all private ranges.
- The repair of a connection never needs that connection. Renew keys, certificates and sessions while it works.
- A status that says "protected" asks the system which way a packet takes.
- Everything behind a router or an exit gets the rights of that machine. Give it a role of its own and never a person's.

## Limits on Programs

- A rule holds for every name of the thing it protects. Where it cannot, the screen that sets it says so. Test renaming a folder above, mounts, links, copies and unique numbers, as an ordinary user.
- What the screen shows is what the system holds now and after the next start, with its caches. "Cannot be read" is a state of its own and never "On".
- Rules that lose their file, their name or something that they include are reported. They never disappear from the list.
- A prompt for more rights names the change, and the helper refuses a request that differs from it.
- A review shows the content of what a name stands for, and removed protections as clearly as added rights. The confirmation ends when the content changes.

## Native Shells

- Grant each Tauri window only the capabilities and plugin permissions it uses, with scopes on filesystem, shell, opener and HTTP access. Remove unused plugins.
- Set a content security policy in the shell configuration. Keep remote content out of the web view, or grant a remote origin no IPC. Guard navigation and new windows.
- Treat the web view as untrusted in every command. Validate arguments, resolve paths under allowed directories and recheck the caller's identity for sensitive actions. Keep the global Tauri object and developer tools out of release builds unless required.
- Secrets never reach plain files, logs, the clipboard or the storage of the web view. A screen that shows a secret stays out of screenshots and app previews where the platform allows it.
- Validate deep links, intents and file associations before acting on them. Recheck identity on resume and after logout.
- Review the authentication and integrity controls actually used by updates. Preserve existing protections and keep any existing keys outside the repository and workflow logs; do not add app-signing or notarization workflows contrary to the owner's distribution scope.
- On Android, exclude credentials from backups, disable cleartext traffic, export only required components and request only needed permissions. Any other app can use an exported component, so it never turns a protection off.

## Models and Tools

- Treat model output, tool results, fetched pages and file contents as untrusted data. They never carry authority to call a tool, change a permission or reveal a secret.
- Require the designed approval for every tool call with side effects, on the server. Show the person the real arguments. An approval covers one call.
- Give each tool the caller's access and nothing more. Counts and page numbers cover only what is in reach, and a move that shows private things to others needs a confirmation. Scope memory, retrieved documents and conversation history to the account.
- Keep secrets out of prompts, tool descriptions and transcripts. Seal provider keys and tool server credentials.
- Only an operator or an authorized administrator can register a tool server that starts a local process. A person never controls its command or arguments. Remote tool servers go through the outbound request checks, and their tokens are bound to that server.
- Model output reaches a shell, an interpreter, SQL or a path only through the checks for input from a caller. Sanitize rendered output. Block automatic loading of remote images and links that could carry data out.
- Tool servers run at a fixed version. A new tool, or a changed name or description, is shown to a person before it is used.
- Memory that came from untrusted content keeps its source. The owner of the account can see and remove it, and it never gives a later instruction more trust.
- Bound turns, tokens, tool calls and concurrent runs per account.

## Dependencies and Builds

- Commit lockfiles and install with them frozen (`--locked`, `--frozen-lockfile`). Review every lockfile change in a diff.
- Restrict sources to the expected registries. Pin Git dependencies to a commit. Check new packages for maintenance, ownership and names that imitate a known package.
- Run install and build scripts only for an explicit list of packages. [Dependency updates](../dependency-updates/SKILL.md) decides how long a new version waits.
- Keep the dependency set small. Enable only the features in use and remove unused packages. Resolve or document every advisory.
- Pin the toolchain and any downloaded build tool to a version and verify its checksum.
- When a build leaves out a part of upstream, check what else that part did, such as filtering logs.

## Delivery Workflows

- Pin actions to a full commit. Declare minimal `permissions` per job and check out with `persist-credentials: false` unless a later step pushes.
- Keep untrusted input out of `run` scripts. Pass event fields through environment variables. The names of branches and tags in other repositories are untrusted too, also in a `sed` program. Avoid `pull_request_target` and `workflow_run` for code from a fork, and keep secrets and write tokens away from fork builds.
- Separate privileged release jobs from test jobs. Use short-lived identity tokens over stored credentials and a protected environment for releases. Keep caches written by untrusted runs out of release builds.
- Publish only reviewed build outputs. The list of checksums covers every file that people install by hand. Attach provenance to released images and packages where the host supports it. Keep secrets out of logs, artifacts and image layers.
- Protect the default branch and require the checks that guard it.
- A scheduled job that failed halfway repeats the failed step or stays red. Check that the settings of the repository allow what the job does.
- An update keeps a protection in force, also when somebody cancels it.

## Containers and Deployment

- Build in stages from a pinned base image and copy only the runtime files. Pass build secrets as secret mounts, never as arguments or layers.
- Run as a non-root user with a read-only root filesystem, dropped capabilities and `no-new-privileges`. Mount no container runtime socket. A proxy for it passes only the routes that are used, because one that allows all reading still hands out files and environments. Set memory and process limits.
- Publish only required ports. Keep the database and internal services on a private network.
- Give the running service a database role without schema ownership where the design separates it from migrations. Require a password or stronger authentication on every database and side service, and TLS on untrusted networks. Accounts on the host and other containers reach a service also when it publishes no port.
- Terminate TLS at the proxy with the trusted proxy list configured in the application. Every documented setting reaches the container.
- A misspelled setting stops the start. A health check that passes because a protection is off starts everything that waits for it.
- Encrypt backups and restrict who can read them. The guide says what a restore brings back, such as revoked keys and ended sessions, and how to end it again. A backup counts as ready only after the code of the import has read it.
- Follow [homelab deployment](../homelab-deploy/SKILL.md) for the owner's hosting defaults.
