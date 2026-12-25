#!/usr/bin/env bash
# Runs the API's planning tests with encrypted accounts on unlocked devices (packages/client), which
# must answer like the server does for other accounts.
# Run it with DATABASE_URL set, like the database tests.
set -euo pipefail

# Not on a device: the server's own routes, and tests that read or write tables directly.
# `encrypted::` and `sealed::` test encryption itself.
skip=(
  administrator_reset signs_in_and_revokes rejects_malformed_requests
  attachments:: backups:: browser:: encrypted:: jobs:: mcp:: oauth:: providers::
  moves::bulk:: sealed:: stream::
  changes::changes_only_expose_the_callers_committed_edits
  fields::scheduled_cycles_are_scoped_and_idempotent
  progress::records_the_first_owner_scoped_progress_observation
  projects::scopes_projects_and_links_to_real_sessions
  sharing::accepting_an_invitation_waits_for_the_recipients_conversion
  sharing::deleting_shared_records_ends_access_and_allows_encryption
  views::duplicate_view_preserves_settings_and_requires_a_current_owned_source
  views::limits::
)
arguments=()
for name in "${skip[@]}"; do
  arguments+=(--skip "$name")
done

MILESTONES_PLANNING=device cargo test -p milestones-api --test auth -- --ignored "${arguments[@]}"
