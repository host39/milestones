---
name: security-check
description: Safeguards to apply while writing code that touches a trust boundary, and the review of such a change, of a security fix or of a requested hardening pass. For a whole repository use review-project.
---

# Security Check

A check finds ways the system can be misused, proves them and turns each confirmed finding into a fix or a tracked item. Review behavior and keep rewrites out of scope.

## While Writing Code

Apply safeguards where the change touches a trust boundary. Validate input, check access and ownership on the server, scope queries to the verified caller, bind values and allowlist identifiers, bound resource use, and keep secrets and private data out of code, logs, artifacts and public issues. Use the official [RSAuth](https://github.com/atb00ker/rsauth) integration for applications with accounts. Test relevant denied and failure paths.

Fix in-scope security defects. Block the affected release for unresolved material risks such as unauthorized access or data loss. Keep routine work focused on the changed behavior. Use the rest of this page for sensitive changes and confirmed findings.

## Choose the Scope

| Request | Review |
| --- | --- |
| Sensitive implementation or a reported defect | Follow the affected paths through callers, storage, logs and UI. Test the expected and denied cases. |
| Owner-activated hardening | Confirm the agreed items and prioritize real exposure and impact. Record proof for each completed item. |
| Full [project review](../review-project/SKILL.md), also of a library | Use the threats, tools, areas and severities of this page. Leave out the attacks and start no audit. |
| Library or SDK | Review the defaults and public API that every consumer inherits, and hold each framework adapter and plain helper to the same checks. A finding reaches every application that uses it. |

Use an independent reviewer for high-risk changes where available. Follow [model selection](../../shared/MODELS.md) and keep security review on a tier at least as capable as the one that wrote the code.

## Model the Threats

Read the target's security decisions, its project-specific security review skill when one exists, and the current provider contract. Then note the following before reading code closely.

1. **Assets.** Accounts, sessions, credentials, keys, each user's data, operator configuration, and the integrity of builds and releases.
2. **Actors.** An anonymous caller, a signed-in user, another user of the same instance, an administrator, a sync peer or connected server, untrusted content (a file, a page, model output, a tool result), a compromised dependency or workflow, and someone holding a device or a backup.
3. **Entry points.** Routes, event streams, background jobs, schedulers, IPC commands, deep links, imports, webhooks, tool servers, command line arguments and environment variables.
4. **Boundaries.** Where data crosses from one of those actors into code that acts with more authority.

For each entry point in scope, establish who can reach it, what they control, what it can read or change, and what happens when it fails. For a change, start with the diff against its base and follow it to every caller and consumer. A default that fails open is a finding.

## Run the Tools

Run the target's own security workflow first when it has one, and the tools that it already configures. Then add trusted ones for the affected ecosystem. Install from the official registry at a pinned version, or record the tool as not run.

| Target | Tools |
| --- | --- |
| Rust dependencies | `cargo audit`, `cargo deny check` (advisories, bans, sources, licenses) |
| JavaScript dependencies | `pnpm audit --prod`, or the audit command of the package manager in use |
| Go dependencies | `govulncheck ./...` |
| Any lockfile | OSV-Scanner, `osv-scanner scan source -r .` |
| Secrets | Gitleaks on the tree, `gitleaks dir --redact`, and once on the history for a review of the whole repository, `gitleaks git --redact` |
| GitHub workflows | `zizmor`, `actionlint` |
| Code patterns | Semgrep with the language rulesets, strict Clippy, the target's configured static analysis |
| Containers | Hadolint on Dockerfiles, Trivy on configuration and built images, Checkov on the infrastructure files |

A fresh cloud session usually has none of these tools installed. Install them for the session, for example `cargo install --locked`, `go install` or `pip install` at a pinned version. Clones there are often shallow, so fetch the full history (`git fetch --unshallow`) before a history scan.

Confirm what each tool actually scanned. A clean run covers only those files. For an advisory in a parser or protocol library, try the advisory's input against the project's own entry point before rating it. Triage every hit by reachability in this project. An ignored advisory needs a reason and a review date in the tool's configuration. Search for exposed secrets without reproducing their values. Run the [applicable tests](../run-checks/SKILL.md) including required target checks.

## Review by Area

Tools find known patterns. Access rules, isolation and design flaws need reading. Choose the areas the scope touches from the [area checks](CHECKS.md) and record a result for each one reviewed. They cover the OWASP Top 10 and similar lists, as [standards](STANDARDS.md) shows.

| Area | Covers |
| --- | --- |
| [Accounts and sessions](CHECKS.md#accounts-and-sessions) | Sign-in, recovery, tokens, cookies, federation |
| [Access and isolation](CHECKS.md#access-and-isolation) | Ownership, roles, cross-account paths |
| [Input and resources](CHECKS.md#input-and-resources) | Validation, injection, files, limits |
| [HTTP surface](CHECKS.md#http-surface) | Origins, headers, errors, exposed endpoints |
| [Outbound requests](CHECKS.md#outbound-requests) | Destinations a user can influence, TLS, third parties |
| [Secrets and cryptography](CHECKS.md#secrets-and-cryptography) | Keys, storage, logs, encrypted data boundaries |
| [Logging and errors](CHECKS.md#logging-and-errors) | Security events, failures that deny |
| [Web client](CHECKS.md#web-client) | Rendering, browser storage, service workers |
| [Programs on a device](CHECKS.md#programs-on-a-device) | Files of other accounts, helpers, local ports, stored settings |
| [Networks and firewalls](CHECKS.md#networks-and-firewalls) | Routes, DNS, tunnels, rules for apps |
| [Limits on programs](CHECKS.md#limits-on-programs) | Sandboxes, access rules, helpers with more rights |
| [Native shells](CHECKS.md#native-shells) | Tauri capabilities, IPC, mobile packaging |
| [Models and tools](CHECKS.md#models-and-tools) | Prompt injection, tool approval, MCP servers |
| [Dependencies and builds](CHECKS.md#dependencies-and-builds) | Lockfiles, sources, install scripts |
| [Delivery workflows](CHECKS.md#delivery-workflows) | Permissions, triggers, releases |
| [Containers and deployment](CHECKS.md#containers-and-deployment) | Images, runtime, database roles, proxies |

## Prove and Rate

A finding is confirmed when a test or a reproduction shows it on the current candidate. Label anything else as suspected and say what would confirm it. Rate by impact and by reachability under the default configuration.

| Severity | Meaning | Response |
| --- | --- | --- |
| Critical | Exploitable now, such as account takeover, another user's data or an exposed secret | Contain and fix promptly. Verify with regression evidence before shipping. |
| High | Exploitable with effort or a likely configuration, such as a realistic cross-account path | Fix in scope and prove the denied case. Block affected delivery if unresolved. |
| Medium | Weakens a defense or needs a second defect to matter | Fix small issues in scope. Track larger work in the shared hardening issue. |
| Low | Hygiene and defense in depth | Fix when trivial. Otherwise track it in the shared hardening issue. |

## Fix

- Write the test that fails first. Cover the denied case and the path that led to it.
- Fix the class at the shared layer, such as the guard, the extractor or the query helper. Search for the same pattern elsewhere and fix those sites too.
- Deny by default. Remove the vulnerable path entirely, following the [compatibility policy](../code-quality/COMPATIBILITY.md).
- Treat an exposed secret as compromised. Ask the owner to rotate it. Deleting it from the tree or its history does not restore it.

## The Hardening Issue

During application delivery or active maintenance, find the project's security-hardening issue. If missing, create one GitHub issue with the `human-blocked` label, creating that label if necessary. Reuse it across PRs. If labeling is unavailable, mark the issue as awaiting human activation in its title and body, and keep it outside the queue.

Track costly optional improvements and wider audits there with the risk, priority and how to verify each item. Keep sensitive details in an authorized private channel. Only the owner can activate this work and clear the block. Respect an active or completed pass. Avoid duplicate tickets and repeated audits. A read-only review, a tooling repository or a documentation-only request does not call for issue creation.

## Report

Report confirmed findings with location, impact, fix and verification. List each area as reviewed with its result, the tools that ran and the ones that did not with the reason, and material untested paths. Give the owner sensitive details through an authorized private channel. Keep public tracking safe for disclosure until the fix ships.
