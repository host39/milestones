# ADR-007: AI Apps and Taskies for Encrypted Accounts

## Status

Accepted. #401 replaces the earlier division between readable and encrypted accounts.

## Decision

The hosted MCP connector opens an account for a bounded job through RSAuth when the account allows its server to open the data. The job runs the existing planning engine. It enforces token scopes and the account’s project limits, honors project exclusions, and logs writes for review and undo. The job drops the key with the account snapshot. Users can pause access and disconnect a client independently of their ordinary sessions.

The local `milestones-mcp` process opens the same records on the user’s computer. It can obtain a permitted server-held key or unlock with a device-only key. Its token and key stay with the local process and its secret store. A Copilot plugin follows the same device-side model. The AI service receives the tool arguments and results used in the conversation.

Backup creation and import remain in device Settings. The hosted connector has no archive jobs or backup tools. AI backup export is tracked in #402.

Taskies links must use the encrypted planning engine. A linked operation that the peer cannot perform returns an explicit unavailable result. The cross-application protocol and integration test also depend on Taskies #347.

## Consequences

Server work is bounded by the queue, encrypted read budget and deadline. A locally opened account can work within the local device’s capacity. The application cannot run a hosted planning tool when the account withholds its server key. No hosted request is forwarded to a browser with an open vault.
