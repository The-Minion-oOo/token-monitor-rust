#!/usr/bin/env bash
# Opens one issue for a Token Monitor release or a scanner build that this repository doesn't have yet.
# With --dry-run it only prints the titles.
set -euo pipefail
cd "$(dirname "$0")/.."
upstream=Javis603/token-monitor

open_once() {
  local title=$1 body=$2
  if [[ ${dry_run:-} ]]; then
    echo "$title"
    return
  fi
  # Closed ones count too, so that a version I skipped doesn't come back.
  local titles
  titles=$(gh issue list --state all --limit 1000 --json title --jq '.[].title')
  if ! grep -Fxq -- "$title" <<<"$titles"; then
    gh issue create --title "$title" --body "$body"
  fi
}

[[ ${1:-} != --dry-run ]] || dry_run=1
tag=$(gh api "repos/$upstream/releases/latest" --jq .tag_name)
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Unexpected release name" >&2; exit 1; }
if ! grep -Fxq "### $tag" <(tr -d '\r' <docs/PARITY_CHECKLIST.md); then
  open_once "[Chore] Follow Token Monitor $tag" \
    "Token Monitor $tag is out. [Release notes](https://github.com/$upstream/releases/tag/$tag)

- [ ] List the changes in the parity checklist.
- [ ] Build them and compare both apps."
fi

commit=$(gh api -H 'Accept: application/vnd.github.raw' \
  "repos/$upstream/contents/scripts/vendor/tokscale.json?ref=$tag" --jq .commit)
[[ $commit =~ ^[0-9a-f]{40}$ ]] || { echo "Unexpected scanner commit" >&2; exit 1; }
if ! grep -Fq "$commit" scripts/packaging/windows-portable.ps1; then
  open_once "[Chore] Use the Tokscale build ${commit:0:8}" \
    "Token Monitor $tag uses another build of the scanner. [Changes](https://github.com/Javis603/tokscale/commits/$commit)

- [ ] Compare the totals of both builds.
- [ ] Update the build and its checksums in the packages."
fi
