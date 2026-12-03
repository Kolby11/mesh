# Shared by the Codex and Claude Code backlog launchers.

assert_main_and_clean() {
    local branch
    branch=$(git -C "$ROOT" branch --show-current)
    [[ "$branch" == main ]] || die "refusing to run on '$branch'; checkout main first"

    if [[ -n "$(git -C "$ROOT" status --porcelain)" ]]; then
        git -C "$ROOT" status --short >&2
        if ((ALLOW_DIRTY)); then
            printf '%s-backlog-runner: continuing with existing changes because --allow-dirty was supplied\n' "$RUNNER" >&2
        else
            die "working tree is not clean; commit or set aside existing changes first (or pass --allow-dirty to resume an interrupted turn)"
        fi
    fi
}

build_prompt() {
    local line=$1
    local item=$2

    cat <<EOF
You are one worker in an unattended MESH backlog implementation loop.

Implement exactly the unchecked backlog item currently beginning at line $line
of docs/BACKLOG.md:

$item

Before editing:
- Read AGENTS.md, docs/architecture/overview.md, docs/spec/README.md,
  docs/spec/00-philosophy.md, docs/BACKLOG.md, .planning/STATUS.md, .planning/README.md, and the relevant
  current log/audit files.
- Re-read docs/BACKLOG.md immediately before deciding the item; line numbers
  may have shifted since this prompt was prepared.
- Check the existing code and tests, and inspect the relevant history when it
  prevents repeating an earlier failed approach.

Implementation rules:
- Work directly on the existing main branch. Do not create or switch branches,
  worktrees, or commits for unrelated work.
- Implement only this one backlog item. Do not start another item or refactor
  unrelated code.
- Preserve normal repository terminology and architecture boundaries.
- Run focused tests first, then the broadest relevant validation that is
  practical. Record real failures rather than claiming success.
- When the item is genuinely complete, delete its unchecked item from
  docs/BACKLOG.md, append its dated record to the current .planning/log/YYYY-MM.md
  (or the performance log when this is performance work), and update
  .planning/STATUS.md only if the in-flight work changed.
- Create exactly one commit containing the implementation and the required
  tracking updates. Do not amend, reset, rebase, or create a second commit.
- Do not push to any remote.
- If the item is blocked or cannot be completed safely, do not fake completion,
  do not remove it from the backlog, and do not commit. Leave useful diagnostics
  in the final response and stop.

Final response:
Return only JSON matching the supplied schema. Set status to complete only if
the single commit was created and validation passed. Include the commit hash,
the tests actually run, and a concise summary.
EOF
}

commit_extra_worktree_changes() {
    local status

    status=$(git -C "$ROOT" status --short)
    [[ -n "$status" ]] || return 0

    printf 'Preserving additional worktree changes in a separate commit:\n%s\n' \
        "$status" >&2
    git -C "$ROOT" add -A
    if git -C "$ROOT" diff --cached --quiet; then
        return 0
    fi

    git -C "$ROOT" commit -m "$RUNNER: preserve additional worktree changes" >&2
}

run_backlog() {
    local before after claimed selection line item event_file stderr_file prompt final_response
    local successful_features=0
    cd -- "$ROOT"

    while ((MAX_FEATURES == 0 || successful_features < MAX_FEATURES)); do
        before=$(git rev-parse HEAD)
        selection=$(python3 "$SCRIPT_DIR/backlog_commit.py" select "$before")
        if [[ -z "$selection" ]]; then
            printf 'No unchecked backlog items remain.\n'
            return
        fi
        line=$(jq -er '.line' <<<"$selection")
        item=$(jq -er '.item' <<<"$selection")
        if ((DRY_RUN)); then
            print_configuration
            printf 'next item: %s\n' "$item"
            return
        fi
        assert_main_and_clean
        if [[ -z "$TMP_DIR" ]]; then
            create_temp_dir
        fi
        event_file="$TMP_DIR/turn-$((successful_features + 1)).jsonl"
        stderr_file="$TMP_DIR/turn-$((successful_features + 1)).stderr"
        prompt=$(build_prompt "$line" "$item")
        printf '\n=== feature %s: %s ===\n' "$((successful_features + 1))" "$item"
        if ! run_feature "$prompt" "$event_file" "$stderr_file"; then
            die "$AGENT turn failed; inspect the repository and the captured session before retrying"
        fi
        final_response=$(read_final_response "$event_file")
        [[ -n "$final_response" ]] || die "$AGENT did not return its required structured result"
        claimed=$(jq -er 'select(type == "object" and .status == "complete") | .commit | strings' <<<"$final_response") ||
            die "$AGENT did not report a complete feature with a commit hash"
        printf '%s result: %s\n' "$AGENT" "$final_response"
        after=$(git rev-parse HEAD)
        [[ "$(git branch --show-current)" == main ]] || die "feature commit must be on main"
        python3 "$SCRIPT_DIR/backlog_commit.py" verify "$before" "$after" "$claimed"
        commit_extra_worktree_changes
        successful_features=$((successful_features + 1))
        printf 'Committed feature %s as %s\n' "$successful_features" "$after"
        after_feature "$event_file"
    done
    printf 'Reached --max-features=%s.\n' "$MAX_FEATURES"
}
