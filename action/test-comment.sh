#!/usr/bin/env bash
#
# Tests for comment.sh, run against a fake `gh` that lists the canned
# comments only from the pull request's comments endpoint, through the
# script's own `--jq` filter and jq, logs each write, and fails a write
# with the error FAKE_ERROR gives, or the list with FAKE_LIST_ERROR's.
#
#   action/test-comment.sh
#
# The Markdown below holds literal backticks, not command substitutions.
# shellcheck disable=SC2016
set -euf -o pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/test-comment.XXXXXX")
trap 'rm -rf "$work"' EXIT

mkdir "$work/bin"
cat > "$work/bin/gh" <<'FAKE'
#!/usr/bin/env bash
set -euf -o pipefail
[ "$1" = api ] || { echo "fake gh: no $1" >&2; exit 2; }
shift
method=GET endpoint="" filter="" field=""
while [ $# -gt 0 ]; do
  case "$1" in
    --method) method=$2; shift ;;
    --jq) filter=$2; shift ;;
    -F | --field) field=$2; shift ;;
    --paginate) ;;
    -*) echo "fake gh: no option $1" >&2; exit 2 ;;
    *) endpoint=$1 ;;
  esac
  shift
done
if [ "$method" = GET ]; then
  [ "$endpoint" = "repos/$GITHUB_REPOSITORY/issues/$PR/comments" ] ||
    { echo "fake gh: no list at $endpoint" >&2; exit 2; }
  if [ -n "${FAKE_LIST_ERROR:-}" ]; then
    echo "gh: $FAKE_LIST_ERROR" >&2
    exit 1
  fi
  jq -r "$filter" "$FAKE_COMMENTS"
  exit
fi
echo "$method $endpoint $field" >> "$FAKE_LOG"
if [ -n "${FAKE_ERROR:-}" ]; then
  echo "gh: $FAKE_ERROR" >&2
  exit 1
fi
FAKE
chmod +x "$work/bin/gh"

with_changes=$(printf '%s\n' '<!-- asbuilt-diff -->' '**`m.c4`: 1 change in `1234567..abcdefa`**' '' '```diff' '+ module a.b' '```')
no_change=$(printf '%s\n' '<!-- asbuilt-diff -->' '<!-- asbuilt-diff: no change -->' '**`m.c4`: no change in `1234567..abcdefa`**')
bot='"user": {"login": "github-actions[bot]"}'
someone='"user": {"login": "someone"}'

failures=0
# run <name> <body> <comments JSON> [PR] [FAKE_ERROR]: runs comment.sh,
# leaving its exit status in $status, its output in $out, and its writes
# in $writes.
run() {
  name=$1
  printf '%s\n' "$2" > "$work/body.md"
  printf '%s\n' "$3" > "$work/comments.json"
  : > "$work/log"
  : > "$work/summary"
  status=0
  out=$(PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r GITHUB_STEP_SUMMARY="$work/summary" \
    PR="${4-7}" FAKE_ERROR="${5:-}" FAKE_LIST_ERROR="${LIST_ERROR:-}" \
    FAKE_COMMENTS="$work/comments.json" FAKE_LOG="$work/log" \
    bash "$here/comment.sh" "$work/body.md" 2>&1) || status=$?
  writes=$(cat "$work/log")
}
expect() {
  if [ "$2" != "$3" ]; then
    echo "FAIL $name: $1: got \"$2\", expected \"$3\""
    printf '    %s\n' "$out"
    failures=$((failures + 1))
  fi
}

run "a change with no earlier comment is posted" "$with_changes" '[]'
expect writes "$writes" "POST repos/o/r/issues/7/comments body=@$work/body.md"

run "a change updates the comment posted before" "$with_changes" \
  "[{\"id\": 11, $someone, \"body\": \"hi\"}, {\"id\": 12, $bot, \"body\": \"<!-- asbuilt-diff -->\\n**x**\"}]"
expect writes "$writes" "PATCH repos/o/r/issues/comments/12 body=@$work/body.md"

run "a comment edited in the web UI, with CRLF line endings, is still found" "$with_changes" \
  "[{\"id\": 17, $bot, \"body\": \"<!-- asbuilt-diff -->\\r\\n**x**\"}]"
expect writes "$writes" "PATCH repos/o/r/issues/comments/17 body=@$work/body.md"

run "someone else's comment that starts with the marker is never edited" "$with_changes" \
  "[{\"id\": 13, $someone, \"body\": \"<!-- asbuilt-diff -->\\n**x**\"}]"
expect writes "$writes" "POST repos/o/r/issues/7/comments body=@$work/body.md"

run "the bot's other comments are left alone" "$with_changes" \
  "[{\"id\": 14, $bot, \"body\": \"<!-- asbuilt-diff: no change -->\"}, {\"id\": 15, $bot, \"body\": \"x <!-- asbuilt-diff -->\"}]"
expect writes "$writes" "POST repos/o/r/issues/7/comments body=@$work/body.md"

run "no change and no earlier comment posts nothing" "$no_change" '[]'
expect "status and writes" "$status:$writes" "0:"

run "no change updates the comment posted before" "$no_change" \
  "[{\"id\": 16, $bot, \"body\": \"<!-- asbuilt-diff -->\\n**x**\"}]"
expect writes "$writes" "PATCH repos/o/r/issues/comments/16 body=@$work/body.md"

run "every run writes the job summary" "$with_changes" '[]'
expect summary "$(cat "$work/summary")" "$with_changes"

run "outside a pull request only the job summary is written" "$with_changes" '[]' ""
expect "status, writes, and summary" "$status:$writes:$(cat "$work/summary")" "0::$with_changes"

run "a token that may not write leaves the job summary and passes" "$with_changes" '[]' 7 \
  "Resource not accessible by integration (HTTP 403)"
expect status "$status" 0
case "$out" in
  *"::notice title=asbuilt::"*) ;;
  *) expect notice "$out" "a ::notice" ;;
esac

run "a token that may not write still leaves the job summary" "$with_changes" '[]' 7 \
  "Resource not accessible by integration (HTTP 403)"
expect summary "$(cat "$work/summary")" "$with_changes"

LIST_ERROR="Resource not accessible by integration (HTTP 403)" \
  run "a token that may not read the comments leaves the job summary and passes" "$with_changes" '[]'
expect "status, writes, and summary" "$status:$writes:$(cat "$work/summary")" "0::$with_changes"

run "any other failure to write fails the step" "$with_changes" '[]' 7 \
  "Validation Failed (HTTP 422)"
expect status "$status" 1

run "a rate limit fails the step, though GitHub sends it as a 403" "$with_changes" '[]' 7 \
  "You have exceeded a secondary rate limit (HTTP 403)"
expect status "$status" 1

run "output without the marker fails the step and posts nothing" "**m.c4: 1 change**" '[]'
expect "status and writes" "$status:$writes" "1:"

run "output without the marker fails outside a pull request too, with no summary" "**m.c4: 1 change**" '[]' ""
expect "status and summary" "$status:$(cat "$work/summary")" "1:"

# The markers comment.sh matches are the ones asbuilt writes.
name="the script's markers are asbuilt's"
rust="$here/../crates/asbuilt/src/diff.rs"
for constant in MARKER:marker NO_CHANGE_MARKER:no_change; do
  wrote=$(sed -n "s/^pub(crate) const ${constant%%:*}: &str = \"\(.*\)\";\$/\1/p" "$rust")
  matched=$(sed -n "s/^${constant#*:}='\(.*\)'\$/\1/p" "$here/comment.sh")
  out="$rust and $here/comment.sh"
  expect "${constant%%:*}" "$matched" "${wrote:-(not found in diff.rs)}"
done

if [ "$failures" -gt 0 ]; then
  echo "$failures failed"
  exit 1
fi
echo "comment.sh: every case passed"
