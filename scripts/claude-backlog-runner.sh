#!/usr/bin/env bash

# Run one Claude Code turn per backlog item. Every successful turn must leave
# one validated backlog commit on main, remove its backlog item, and add the
# required log record before the next item is attempted. Any additional
# worktree changes are preserved in a separate recovery commit.

set -Eeuo pipefail
IFS=$'\n\t'

usage() {
    cat <<'EOF'
Usage: scripts/claude-backlog-runner.sh [options]

Run Claude Code against the next unchecked item in docs/BACKLOG.md. The runner
requires a clean main branch by default and exactly one validated backlog
commit per item; extra changes are committed separately after validation.

Options:
  --dry-run                 Show the next item and configuration without running Claude
  --max-features N          Stop after N successful items (default: unlimited)
  --once                    Alias for --max-features 1
  --allow-dirty             Resume an interrupted turn with existing changes;
                            preserve them in a separate commit after success
  -h, --help                Show this help

Environment:
  CLAUDE_MODEL              Optional model override; otherwise Claude config applies
  CLAUDE_WIFI_RECOVERY      Set to 0 to disable NetworkManager recovery
                            (default: 1)
  CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS
                            Minimum seconds between recovery attempts (default: 30)
  CLAUDE_USAGE_RETRY_SECONDS
                            Seconds between retries after a usage-limit response
                            (default: 300; retries continue indefinitely)
  CLAUDE_BIN                Claude executable (default: claude)
EOF
}

die() {
    printf 'claude-backlog-runner: %s\n' "$*" >&2
    exit 1
}

MAX_FEATURES=0
DRY_RUN=0
ALLOW_DIRTY=0

while (($# > 0)); do
    case "$1" in
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        --max-features)
            (($# >= 2)) || die "--max-features requires a positive integer"
            MAX_FEATURES=$2
            [[ "$MAX_FEATURES" =~ ^[1-9][0-9]*$ ]] || die "--max-features must be a positive integer"
            shift 2
            ;;
        --once)
            MAX_FEATURES=1
            shift
            ;;
        --allow-dirty)
            ALLOW_DIRTY=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1"
            ;;
    esac
done

CLAUDE_BIN=${CLAUDE_BIN:-claude}
CLAUDE_WIFI_RECOVERY=${CLAUDE_WIFI_RECOVERY:-1}
CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS=${CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS:-30}
CLAUDE_USAGE_RETRY_SECONDS=${CLAUDE_USAGE_RETRY_SECONDS:-300}
CLAUDE_MODEL=${CLAUDE_MODEL:-}

[[ "$CLAUDE_WIFI_RECOVERY" == 0 || "$CLAUDE_WIFI_RECOVERY" == 1 ]] || die "CLAUDE_WIFI_RECOVERY must be 0 or 1"
[[ "$CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS" =~ ^[1-9][0-9]*$ ]] || die "CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS must be a positive integer"
[[ "$CLAUDE_USAGE_RETRY_SECONDS" =~ ^[1-9][0-9]*$ ]] || die "CLAUDE_USAGE_RETRY_SECONDS must be a positive integer"

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(git -C "$SCRIPT_DIR/.." rev-parse --show-toplevel 2>/dev/null) || die "not inside a Git repository"
SCHEMA="$SCRIPT_DIR/claude-backlog-runner.schema.json"

[[ -f "$SCHEMA" ]] || die "missing $SCHEMA"
if [[ "$CLAUDE_BIN" == */* ]]; then
    [[ -x "$CLAUDE_BIN" ]] || die "Claude executable not found or not executable: $CLAUDE_BIN"
else
    command -v "$CLAUDE_BIN" >/dev/null 2>&1 || die "Claude executable not found: $CLAUDE_BIN"
fi
command -v jq >/dev/null 2>&1 || die "jq is required to parse Claude JSONL output"
SCHEMA_CONTENT=$(<"$SCHEMA")

RUNNER=claude
AGENT=Claude
source "$SCRIPT_DIR/backlog-runner-common.sh"

print_configuration() {
    printf 'repository: %s\n' "$ROOT"
    printf 'branch: %s\n' "$(git -C "$ROOT" branch --show-current)"
    printf 'permissions: --dangerously-skip-permissions (always enabled)\n'
    printf 'allow dirty recovery: %s\n' "$ALLOW_DIRTY"
    printf 'Wi-Fi recovery: %s (cooldown %ss)\n' "$CLAUDE_WIFI_RECOVERY" "$CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS"
    printf 'usage-limit retry: every %ss, indefinitely\n' "$CLAUDE_USAGE_RETRY_SECONDS"
    printf 'session policy: fresh Claude session per backlog item\n'
}

create_temp_dir() {
    local parent

    for parent in "${TMPDIR:-}" /tmp; do
        [[ -n "$parent" && -d "$parent" && -w "$parent" ]] || continue
        if TMP_DIR=$(mktemp -d "$parent/mesh-claude-runner.XXXXXX"); then
            if [[ -n "${TMPDIR:-}" && "$parent" != "$TMPDIR" ]]; then
                printf 'claude-backlog-runner: TMPDIR is unavailable; using %s\n' "$parent" >&2
            fi
            return 0
        fi
    done

    die "could not create a temporary directory; checked TMPDIR and /tmp"
}

TMP_DIR=''
trap 'if [[ -n "$TMP_DIR" ]]; then rm -rf -- "$TMP_DIR"; fi' EXIT

last_saved_wifi_uuid() {
    local profiles

    command -v nmcli >/dev/null 2>&1 || return 1
    profiles=$(nmcli -t -f UUID,TYPE,TIMESTAMP,AUTOCONNECT connection show 2>/dev/null) || return 1
    awk -F: '
        $2 == "802-11-wireless" {
            if ($3 ~ /^[0-9]+$/ && $3 + 0 > best_timestamp + 0) {
                best_timestamp = $3
                best_uuid = $1
            }
            if (fallback_uuid == "" && ($4 == "yes" || $4 == "true")) {
                fallback_uuid = $1
            }
        }
        END {
            if (best_uuid != "") {
                print best_uuid
            } else if (fallback_uuid != "") {
                print fallback_uuid
            }
        }
    ' <<<"$profiles"
}

recover_wifi() {
    ((CLAUDE_WIFI_RECOVERY)) || return 0

    if ! command -v nmcli >/dev/null 2>&1; then
        printf '[wifi] nmcli is unavailable; skipping Wi-Fi recovery\n' >&2
        return 0
    fi

    local now last_attempt='' wifi_uuid
    now=$(date +%s)
    if [[ -f "$TMP_DIR/wifi-recovery.last" ]]; then
        read -r last_attempt <"$TMP_DIR/wifi-recovery.last" || true
    fi
    if [[ "$last_attempt" =~ ^[0-9]+$ ]] \
        && ((now - last_attempt < CLAUDE_WIFI_RECOVERY_COOLDOWN_SECONDS)); then
        return 0
    fi
    printf '%s\n' "$now" >"$TMP_DIR/wifi-recovery.last"

    printf '[wifi] network wait detected; attempting saved Wi-Fi recovery\n' >&2
    if ! nmcli radio wifi on >/dev/null 2>&1; then
        printf '[wifi] could not access NetworkManager; skipping recovery\n' >&2
        return 0
    fi

    wifi_uuid=$(last_saved_wifi_uuid || true)
    if [[ -z "$wifi_uuid" ]]; then
        printf '[wifi] no saved Wi-Fi profile found; skipping recovery\n' >&2
        return 0
    fi

    if nmcli --wait 15 connection up uuid "$wifi_uuid" >/dev/null 2>&1; then
        printf '[wifi] requested the most recently used saved Wi-Fi profile\n' >&2
    else
        printf '[wifi] saved Wi-Fi profile is unavailable; continuing Claude retry\n' >&2
    fi
}

run_turn() {
    local prompt=$1
    local event_file=$2
    local stderr_file=$3
    local -a command
    local -a pipeline_status
    local result

    command=("$CLAUDE_BIN" --print --verbose --dangerously-skip-permissions --output-format stream-json --json-schema "$SCHEMA_CONTENT")
    if [[ -n "$CLAUDE_MODEL" ]]; then
        command+=(--model "$CLAUDE_MODEL")
    fi

    set +e
    "${command[@]}" "$prompt" 2>"$stderr_file" \
        | tee "$event_file" \
        | jq --unbuffered -r '
            def shorten:
                tostring
                | gsub("[\\r\\n\\t]"; " ")
                | if length > 180 then .[0:177] + "..." else . end;

            if .type == "system" and .subtype == "init" then
                "[claude] session started: \(.session_id)"
            elif .type == "assistant" then
                .message.content[]?
                | select(.type == "tool_use")
                | "[claude] running \(.name): \((.input.command // .input.cmd // .input | tojson) | shorten)"
            elif .type == "result" and (.is_error // false) then
                "[claude] error: \(.result // .subtype // "turn failed" | shorten)"
            elif .type == "result" then
                "[claude] turn completed"
            elif .type == "error" then
                "[claude] error: \(.error // .message // "unknown error" | shorten)"
            else
                empty
            end
        ' \
        | while IFS= read -r progress; do
            printf '%s\n' "$progress"
            if [[ "$progress" == "[claude] error:"* && "$progress" == *"waiting for network"* ]]; then
                recover_wifi
            fi
        done
    pipeline_status=("${PIPESTATUS[@]}")
    result=${pipeline_status[0]}
    set -e
    cat "$stderr_file" >&2
    return "$result"
}

is_usage_limit_response() {
    local file
    local pattern='usage[[:space:]_-]*limit|session[[:space:]_-]*limit|rate[[:space:]_-]*limit|quota|too many requests|hit your .*limit|limit([[:space:]]+(has|is))?[[:space:]]+reached|out of( extra)? usage'

    file=$2
    if [[ -s "$file" ]] && grep -Eiq -- "$pattern" "$file"; then
        return 0
    fi

    file=$1
    if [[ -s "$file" ]] && jq -r -s '
        .[]
        | select(
            .type == "error"
            or (.type == "result" and (.is_error // false))
            or (.type == "system" and ((.subtype // "") | test("error|limit"; "i")))
          )
        | [(.result // ""), (.error // ""), (.message // ""), (.subtype // "")]
        | .[]
      ' "$file" 2>/dev/null | grep -Eiq -- "$pattern"; then
        return 0
    fi

    return 1
}

wait_for_usage_retry() {
    local remaining=$CLAUDE_USAGE_RETRY_SECONDS
    local chunk

    while ((remaining > 0)); do
        chunk=$remaining
        ((chunk > 60)) && chunk=60
        printf '[usage] Claude usage limit is active; retrying in %ss\n' "$remaining" >&2
        sleep "$chunk"
        remaining=$((remaining - chunk))
    done
}

run_feature() {
    local prompt=$1
    local event_file=$2
    local stderr_file=$3
    local turn_status usage_attempt=0

    while :; do
        if run_turn "$prompt" "$event_file" "$stderr_file"; then
            turn_status=0
        else
            turn_status=$?
        fi

        if is_usage_limit_response "$event_file" "$stderr_file"; then
            usage_attempt=$((usage_attempt + 1))
            printf '[usage] Claude usage limit detected (attempt %s); waiting before retrying this backlog item\n' \
                "$usage_attempt" >&2
            wait_for_usage_retry
            continue
        fi

        return "$turn_status"
    done
}

read_final_response() {
    jq -r -s '
        map(select(.type == "result" and ((.is_error // false) | not)))
        | if length == 0 then ""
          else .[-1]
          | if .structured_output != null then .structured_output
            elif (.result | type) == "object" then .result
            elif (.result | type) == "string" then (.result | fromjson? // .)
            else null
            end
          | if . == null then ""
            elif type == "string" then .
            else tojson
            end
          end
    ' "$1"
}

after_feature() { :; }

run_backlog
