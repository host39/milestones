#!/usr/bin/env bash
# Runs the API's planning tests against packages/device, which must answer like the server.
# Run it with DATABASE_URL set, like the database tests.
set -euo pipefail

# Not on a device: the server's own routes, tests that write or read tables directly, and people
# in shared goals and projects (an encrypted account cannot share yet).
skip=(
  administrator_reset signs_in_and_revokes rejects_malformed_requests
  attachments:: backups:: browser:: jobs:: mcp:: oauth:: providers:: stream::
  assignees:: comments:: notifications:: sealed:: sharing:: status_updates::
  changes::changes_only_expose_the_callers_committed_edits
  fields::scheduled_cycles_are_scoped_and_idempotent
  progress::records_the_first_owner_scoped_progress_observation
  projects::scopes_projects_and_links_to_real_sessions
  views::duplicate_view_preserves_settings_and_requires_a_current_owned_source
)
arguments=()
for name in "${skip[@]}"; do
  arguments+=(--skip "$name")
done

MILESTONES_PLANNING=device cargo test -p milestones-api --test auth -- --ignored "${arguments[@]}"
