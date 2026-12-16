# Security Policy

## Report a Vulnerability

Email [tux-dowry-darling@duck.com](mailto:tux-dowry-darling@duck.com), the contact listed on the [host39 organisation profile](https://github.com/host39). Use the subject **Milestones security report**. Keep details out of public issues, pull requests and discussions.

Include the affected component, commit or build, platform, expected behaviour, what you observed and the potential impact. Use synthetic data and remove credentials, private project content and personal information. Do not send database dumps, backups or unredacted logs. If you need to transfer sensitive evidence, ask for a secure channel first.

If email is unavailable, [open an issue](https://github.com/host39/milestones/issues/new) asking only for a private contact. Wait for a private channel before sharing any details.

Please coordinate disclosure with the maintainers so they can assess the report, prepare a fix and publish guidance for affected users.

## Supported Versions

Milestones is in development and has no published releases. Only the current `main` branch receives security fixes. Older commits, feature branches and CI artifacts receive no backports. Update to the fixed commit on `main` and rebuild any deployed apps.

The [threat model](./docs/security/threat-model.md) describes the current scaffold and tracks protections planned before storing personal data.
