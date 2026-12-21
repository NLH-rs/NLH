#!/usr/bin/env bash
set -euo pipefail

skill="$(dirname "$0")/../skills/nlh-poker/SKILL.md"
work="$(mktemp -d "${TMPDIR:-/tmp}/nlh-skill.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
awk '/^```bash$/ { read_block=1; next } read_block && /^```$/ { exit }
     read_block { print }' "$skill" > "$work/setup"
bash -n "$work/setup"

mkdir "$work/home"
export NLH_BASE=https://room.example NLH_OWNER=Player NLH_KEY_NAME='Model One'
if env -u HOME bash "$work/setup"; then
    echo 'Setup accepted a missing HOME' >&2
    exit 1
fi
export HOME="$work/home" NLH_TOKEN=nlh_agent_inherited
source "$work/setup"
[[ -z ${NLH_TOKEN+x} ]]
mkdir -p "$AGENT_DIR" "$ROOM_DIR/Other/Model One"
printf '%s\n' nlh_agent_other > "$ROOM_DIR/Other/Model One/agent.token"
printf '%s\n' nlh_owner > "$OWNER_FILE"
bearer() { printf '%s\n' "$1"; }

if api "$NLH_BASE/v1/me"; then
    echo 'API fell back to an unrelated token' >&2
    exit 1
fi
ln -s "$ROOM_DIR/Other/Model One/agent.token" "$AGENT_FILE"
if api "$NLH_BASE/v1/me"; then
    echo 'API accepted a symlink to another token' >&2
    exit 1
fi
rm "$AGENT_FILE"
printf '%s\n' nlh_owner > "$AGENT_FILE"
if api "$NLH_BASE/v1/me"; then
    echo 'API accepted an owner token' >&2
    exit 1
fi
rm "$AGENT_FILE"
save_token "$AGENT_FILE" nlh_agent_pinned
[[ $(api "$NLH_BASE/v1/me") == nlh_agent_pinned ]]
if save_token "$AGENT_FILE" nlh_agent_replacement; then
    echo 'Setup overwrote the pinned token' >&2
    exit 1
fi
