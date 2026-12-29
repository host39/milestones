# Standards

This page shows that the [area checks](CHECKS.md) cover the public lists of the most important risks. It holds no checks of its own. A review goes through the areas, and then it can say that it covered these lists as far as they apply. A person refreshes this page about once a year. A review does not look for newer editions.

Checked on 2026-12-28.

## OWASP Top 10, 2025

The [list](https://top10.owasp.org/2025/0x00_2025-Introduction/) for web applications.

| Risk | Covered by |
| --- | --- |
| A01 Broken Access Control | [Access and Isolation](CHECKS.md#access-and-isolation), [Outbound Requests](CHECKS.md#outbound-requests) |
| A02 Security Misconfiguration | [HTTP Surface](CHECKS.md#http-surface), [Containers and Deployment](CHECKS.md#containers-and-deployment) |
| A03 Software Supply Chain Failures | [Dependencies and Builds](CHECKS.md#dependencies-and-builds), [Delivery Workflows](CHECKS.md#delivery-workflows) |
| A04 Cryptographic Failures | [Secrets and Cryptography](CHECKS.md#secrets-and-cryptography), TLS in [Outbound Requests](CHECKS.md#outbound-requests) |
| A05 Injection | [Input and Resources](CHECKS.md#input-and-resources), [Web Client](CHECKS.md#web-client) |
| A06 Insecure Design | [The threat model](SKILL.md#model-the-threats) |
| A07 Authentication Failures | [Accounts and Sessions](CHECKS.md#accounts-and-sessions) |
| A08 Software or Data Integrity Failures | [Delivery Workflows](CHECKS.md#delivery-workflows) |
| A09 Security Logging and Alerting Failures | [Logging and Errors](CHECKS.md#logging-and-errors) |
| A10 Mishandling of Exceptional Conditions | [Logging and Errors](CHECKS.md#logging-and-errors) |

## OWASP API Security Top 10, 2023

The [list](https://owasp.org/projects/api-security-project) for APIs.

| Risk | Covered by |
| --- | --- |
| API1, API3 and API5, access to objects, their fields and functions | [Access and Isolation](CHECKS.md#access-and-isolation) |
| API2, authentication | [Accounts and Sessions](CHECKS.md#accounts-and-sessions) |
| API4, use of resources, and API6, misuse of business flows | [Input and Resources](CHECKS.md#input-and-resources), [Access and Isolation](CHECKS.md#access-and-isolation) |
| API7, requests to other servers, and API10, trust in other APIs | [Outbound Requests](CHECKS.md#outbound-requests) |
| API8, configuration, and API9, forgotten routes | [HTTP Surface](CHECKS.md#http-surface) |

## AI and Tools

For applications with a model, an agent or an MCP server. The lists are the [Top 10 for LLM applications of 2026](https://genai.owasp.org/top-10-for-llm-applications-2026/), the [Top 10 for agentic applications of 2026](https://genai.owasp.org/top-10-for-agentic-applications-2026/) and the [MCP Top 10](https://owasp.org/projects/mcp-top-10?tab=top10).

| Risk | Covered by |
| --- | --- |
| Prompt injection, disclosure of data, excessive agency, unlimited use and hidden context (LLM01, 02, 03, 06, 08) | [Models and Tools](CHECKS.md#models-and-tools) |
| Supply chain, poisoned data and memory, weak retrieval and unsafe output (LLM04, 05, 09, 10, ASI04, 06) | [Models and Tools](CHECKS.md#models-and-tools) |
| Hijacked goals, misused tools, misused rights, code execution and misplaced trust (ASI01, 02, 03, 05, 09) | [Models and Tools](CHECKS.md#models-and-tools) |
| Agents that talk to each other, cascading failures and rogue agents (ASI07, 08, 10) | Applies only when the application runs several agents |
| Misinformation (LLM07) | No security check. The product says that answers can be wrong |

## Other Lists

| List | Use |
| --- | --- |
| [ASVS 5.0](https://github.com/OWASP/ASVS) at level 2 | The measure of how strict the area checks are for an application with several users. Look up a chapter when a check needs more detail |
| [CI/CD Top 10](https://owasp.org/www-project-top-10-ci-cd-security-risks/) | [Delivery Workflows](CHECKS.md#delivery-workflows) and [Dependencies and Builds](CHECKS.md#dependencies-and-builds) |
| [MASVS](https://github.com/OWASP/masvs) for mobile applications | [Native Shells](CHECKS.md#native-shells). Protection against changes to the application itself is out of scope |
| [CWE Top 25](https://cwe.mitre.org/top25/archive/2026/2026_cwe_top25.html) | Name the CWE number in a finding when one fits |
| [NIST SP 800-63B](https://pages.nist.gov/800-63-4/sp800-63b/authenticators) | Passwords, in [Accounts and Sessions](CHECKS.md#accounts-and-sessions) |
