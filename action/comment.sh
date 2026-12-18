#!/usr/bin/env bash
#
# Writes `asbuilt diff --format markdown` output to the job summary and,
# on a pull request, posts it as a comment or edits the one posted
# before.
#
#   action/comment.sh comment.md
#
# Reads GITHUB_REPOSITORY, GITHUB_STEP_SUMMARY, PR (the pull request's
# number, empty outside one), and GH_TOKEN, which `gh` uses.
#
# The comment posted before is the one github-actions[bot] wrote whose
# first line is the marker; one anyone else wrote is never edited. Output
# whose second line is the no-change marker edits that comment and posts
# none of its own. A token that may not write (a fork's pull request, or
# a job without `pull-requests: write`) leaves the job summary with a
# notice and does not fail the step; any other refusal, a rate limit
# among them, fails it.
set -euf -o pipefail

body=$1
marker='<!-- asbuilt-diff -->'
no_change='<!-- asbuilt-diff: no change -->'

if [ "$(sed -n 1p "$body")" != "$marker" ]; then
  echo "::error title=asbuilt::The output does not start with $marker, so it is not one to post: run diff with --format markdown."
  exit 1
fi

cat "$body" >> "$GITHUB_STEP_SUMMARY"

if [ -z "${PR:-}" ]; then
  echo "::notice title=asbuilt::Not a pull request, so the diff is in the job summary only."
  exit 0
fi

# gh api <args>, with a token that may not write ending the step with a
# notice rather than a failure.
api() {
  local err status=0
  err=$(gh api "$@" 2>&1 > "$reply") || status=$?
  [ "$status" -eq 0 ] && return
  case "$err" in
    *"Resource not accessible by integration (HTTP 403)"*)
      echo "::notice title=asbuilt::This token may not write to the pull request (a fork's, or a job without pull-requests: write), so the diff is in the job summary only."
      exit 0
      ;;
  esac
  echo "$err" >&2
  exit 1
}
reply=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/asbuilt-comment.XXXXXX")
trap 'rm -f "$reply"' EXIT

api --paginate "repos/$GITHUB_REPOSITORY/issues/$PR/comments" --jq \
  ".[] | select(.user.login == \"github-actions[bot]\" and (.body | split(\"\\n\") | .[0] | rtrimstr(\"\\r\")) == \"$marker\") | .id"
earlier=$(sed -n 1p "$reply")

if [ -n "$earlier" ]; then
  api --method PATCH "repos/$GITHUB_REPOSITORY/issues/comments/$earlier" -F "body=@$body"
  echo "Updated the diff comment on pull request #$PR."
elif [ "$(sed -n 2p "$body")" = "$no_change" ]; then
  echo "No element or relation changed, and there is no earlier comment to update."
else
  api --method POST "repos/$GITHUB_REPOSITORY/issues/$PR/comments" -F "body=@$body"
  echo "Posted the diff comment on pull request #$PR."
fi
