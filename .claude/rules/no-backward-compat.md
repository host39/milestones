# No Backward Compatibility

Until the `1.0.0` release:

- There is no backward compatibility of any level. Treat the repo as a fresh codebase nobody has set up; everything is ephemeral.
- Never add migration shims, data migrations, legacy fallbacks, deprecated aliases, or compatibility paths.
- Delete old and deprecated code when you find it, with its tests, docs, and env vars.
- Add no code that today's behavior does not need.
- Migrations may be edited, squashed, or deleted (see the `migrations` rule).

From `1.0.0` on, this rule no longer applies and versions follow the `version-bump` skill.
