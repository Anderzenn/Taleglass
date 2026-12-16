#!/usr/bin/env bash
# Sends every file of a release (and its source code) to VirusTotal and adds
# a list of links to the scan results to the release notes.
# Needs VT_API_KEY, GH_TOKEN, GITHUB_REPOSITORY and the tag as $1.
set -euo pipefail
tag=$1
api=https://www.virustotal.com/api/v3
dir=$(mktemp -d)

gh release download "$tag" --repo "$GITHUB_REPOSITORY" --dir "$dir" --pattern '*' --skip-existing
rm -f "$dir"/*.sha256
gh release download "$tag" --repo "$GITHUB_REPOSITORY" --archive tar.gz --output "$dir/Source code (tar.gz)"

# The free API allows 4 requests a minute.
wait_turn() { sleep 16; }

lines=""
for f in "$dir"/*; do
  name=$(basename "$f")
  sum=$(sha256sum "$f" | cut -d' ' -f1)
  known=$(curl -s -o /dev/null -w '%{http_code}' -H "x-apikey: $VT_API_KEY" "$api/files/$sum")
  wait_turn
  if [ "$known" != 200 ]; then
    if [ "$(stat -c %s "$f")" -gt 32000000 ]; then
      url=$(curl -sf -H "x-apikey: $VT_API_KEY" "$api/files/upload_url" | jq -r .data)
      wait_turn
    else
      url="$api/files"
    fi
    curl -sf -H "x-apikey: $VT_API_KEY" -F "file=@$f" "$url" > /dev/null
    wait_turn
  fi
  echo "Sent $name ($sum)"
  lines+="- [$name](https://www.virustotal.com/gui/file/$sum)"$'\n'
done

notes=$(gh release view "$tag" --repo "$GITHUB_REPOSITORY" --json body --jq .body)
notes=${notes%%$'\n'"### Virus scans"*}
printf '%s\n\n### Virus scans\n\nEvery file above was scanned by VirusTotal. Results can take a few minutes to show up.\n\n%s' \
  "$notes" "$lines" > "$dir/notes.md"
gh release edit "$tag" --repo "$GITHUB_REPOSITORY" --notes-file "$dir/notes.md"
