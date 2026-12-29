# Cleanup

Keep cleanup within the requested area and preserve behavior. A row counts only when its check confirms it. Check [compatibility](COMPATIBILITY.md) and the target's release policy first.

| Look for | Confirm with | Then |
| --- | --- | --- |
| Dead code | Clippy, Biome, `tsc` unused checks, `staticcheck`, `dart analyze`, plus a search for callers, feature flags, generated bindings and dynamic entry points | Delete it with its tests, docs and settings |
| Duplicate logic | A search for the same steps in other layers | Keep one copy in the layer that owns it and reuse existing helpers |
| Shims, aliases and fallbacks | The release policy and real consumers | Remove them. From 1.0.0 onward, keep them while a supported consumer remains |
| Stale comments, docs and TODOs | The current behavior | Fix or delete them. Track real outstanding work through the issue process |
| Unused dependencies, features, scripts, environment keys and generated files | The unused dependency check that [Rust](stacks/RUST.md) and [Go](stacks/GO.md) have, elsewhere a search for imports and scripts, real consumers and the rules for committed generated output | Remove them and update the docs that list them |
| Obsolete tests | The requirement they cover | Remove them only when the requirement has gone |

After a rename or a rewrite, search code, comments, messages and documents for the old name. A long string can be split over two lines, where a normal search misses it. [Never weaken a check](../run-checks/SKILL.md) to get it green, and keep the architecture checks passing. Review the final diff, and keep unrelated formatting and speculative rewrites out of the change.
