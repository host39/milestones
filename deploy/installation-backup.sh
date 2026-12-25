#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 || ( $1 != backup && $1 != restore ) ]]; then
  echo 'Usage: bash deploy/installation-backup.sh backup|restore ENV_FILE PROJECT BACKUP_DIRECTORY' >&2
  exit 2
fi

action=$1
env_file=$2
project=$3
directory=$4
if [[ ! -r "$env_file" || ! "$project" =~ ^[a-z0-9][a-z0-9_-]*$ || ! -d "$directory" ]]; then
  echo 'Supply a readable environment file, a Compose project name, and a backup directory.' >&2
  exit 2
fi

compose_file="$(dirname "${BASH_SOURCE[0]}")/compose.yml"
compose() {
  docker compose --env-file "$env_file" --project-name "$project" -f "$compose_file" "$@"
}

if [[ "$action" == backup ]]; then
  api=$(compose ps --status running -q api)
  if [[ -z "$api" ]]; then
    echo 'Start the source stack before taking its backup.' >&2
    exit 1
  fi
  if [[ -e "$directory/database.dump" || -e "$directory/attachments.tar" ]]; then
    echo 'Use a new backup directory for each backup.' >&2
    exit 1
  fi
  umask 077
  set -o noclobber
  compose stop api
  trap 'compose start api' EXIT
  compose exec -T postgres pg_dump -U milestones -Fc milestones > "$directory/database.dump"
  docker cp "$api:/attachments/." - > "$directory/attachments.tar"
  compose start api
  trap - EXIT
  exit
fi

if [[ ! -s "$directory/database.dump" || ! -s "$directory/attachments.tar" ]]; then
  echo 'The restore needs both database.dump and attachments.tar.' >&2
  exit 1
fi
containers=$(compose ps --all -q)
volumes=$(docker volume ls -q --filter "label=com.docker.compose.project=$project")
if [[ -n "$containers" || -n "$volumes" ]]; then
  echo 'Restore requires a new Compose project with no containers or volumes.' >&2
  exit 1
fi

compose up --detach --wait postgres
compose exec -T postgres pg_restore -U milestones --dbname=milestones \
  --single-transaction --no-owner --no-privileges < "$directory/database.dump"
compose exec -T postgres psql -X -U milestones -d milestones -v ON_ERROR_STOP=1 <<'SQL'
BEGIN;
DELETE FROM auth.sessions;
DELETE FROM auth.access_tokens;
UPDATE sealed_spaces SET previous_history = history, history = gen_random_uuid(), restore_seq = seq;
COMMIT;
SQL
compose create --no-build --pull never api
api=$(compose ps --all -q api)
docker cp -a - "$api:/attachments/" < "$directory/attachments.tar"
compose up --detach --no-build --pull never api
