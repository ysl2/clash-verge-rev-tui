#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage:
  ./scripts/tui-rebase-release.sh <old-vendor-branch> [new-stable-tag]

Examples:
  ./scripts/tui-rebase-release.sh vendor/v2.4.7 v2.4.8
  ./scripts/tui-rebase-release.sh vendor/v2.4.7

Notes:
  - Run this from a clean worktree.
  - The script rebases tui/next onto vendor/<new-stable-tag>.
  - It does not fast-forward main for you.
EOF
}

if [[ $# -lt 1 || $# -gt 2 ]]; then
  usage
  exit 1
fi

old_vendor="$1"
new_tag="${2:-}"

repo_root="$(git rev-parse --show-toplevel)"
cd "$repo_root"

if ! git diff --quiet || ! git diff --cached --quiet; then
  echo "error: worktree is not clean" >&2
  echo "commit or stash your changes before rebasing releases" >&2
  exit 1
fi

if ! git rev-parse --verify -q "$old_vendor" >/dev/null; then
  echo "error: old vendor branch not found: $old_vendor" >&2
  exit 1
fi

git fetch upstream --tags

if [[ -z "$new_tag" ]]; then
  new_tag="$(git tag --list 'v*' --sort=-version:refname | grep -Ev -- '-(rc|alpha|beta)' | head -n1)"
fi

if [[ -z "$new_tag" ]]; then
  echo "error: no stable release tag found" >&2
  exit 1
fi

if ! git rev-parse --verify -q "refs/tags/$new_tag^{commit}" >/dev/null; then
  echo "error: tag not found: $new_tag" >&2
  exit 1
fi

new_vendor="vendor/$new_tag"

if ! git rev-parse --verify -q "refs/heads/$new_vendor" >/dev/null; then
  git branch "$new_vendor" "$new_tag"
  echo "created $new_vendor"
else
  echo "using existing $new_vendor"
fi

current_branch="$(git branch --show-current)"
if [[ "$current_branch" != "tui/next" ]]; then
  git switch tui/next
fi

git rebase --onto "$new_vendor" "$old_vendor" tui/next

cat <<EOF
rebase complete

next steps:
  cargo build -p clash-verge-tui
  git switch main
  git merge --ff-only tui/next
EOF
