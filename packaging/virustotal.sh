#!/usr/bin/env bash
# Sends every file of a release (and its source code) to VirusTotal, waits for the
# results and lists them in the release notes. The website reads that list too.
# Needs VT_API_KEY, GH_TOKEN, GITHUB_REPOSITORY and the tag as $1.
set -euo pipefail
tag=$1
api=https://www.virustotal.com/api/v3
dir=$(mktemp -d)

gh release download "$tag" --repo "$GITHUB_REPOSITORY" --dir "$dir" --pattern '*' --skip-existing
rm -f "$dir"/*.sha256
gh release download "$tag" --repo "$GITHUB_REPOSITORY" --archive tar.gz --output "$dir/Source code (tar.gz)"

# The free API allows 4 requests a minute.
vt() { sleep 16; curl -s -H "x-apikey: $VT_API_KEY" "$@"; }

declare -A sums
for f in "$dir"/*; do
  name=$(basename "$f")
  sum=$(sha256sum "$f" | cut -d' ' -f1)
  sums[$name]=$sum
  known=$(vt -o /dev/null -w '%{http_code}' "$api/files/$sum")
  if [ "$known" != 200 ]; then
    if [ "$(stat -c %s "$f")" -gt 32000000 ]; then
      url=$(vt "$api/files/upload_url" | jq -r .data)
    else
      url="$api/files"
    fi
    vt -f -F "file=@$f" "$url" > /dev/null
  fi
  echo "Sent $name ($sum)"
done

# Scans take a few minutes. Ask again until every file has a result, for up to half an hour.
declare -A results
for round in $(seq 1 10); do
  for name in "${!sums[@]}"; do
    [ -n "${results[$name]:-}" ] && continue
    report=$(vt "$api/files/${sums[$name]}")
    stats=$(jq -c '.data.attributes.last_analysis_stats // empty' <<<"$report")
    [ -z "$stats" ] && continue
    total=$(jq '.malicious + .suspicious + .undetected + .harmless' <<<"$stats")
    [ "$total" -gt 0 ] || continue
    flagged=$(jq '.malicious + .suspicious' <<<"$stats")
    results[$name]="flagged by $flagged of $total engines"
    # Name the engines that flagged it, so a false positive can be reported to them.
    who=$(jq -r '[.data.attributes.last_analysis_results | to_entries[]
      | select(.value.category == "malicious" or .value.category == "suspicious")
      | "\(.key): \(.value.result)"] | join(", ")' <<<"$report")
    [ -n "$who" ] && results[$name]+=" ($who)"
    echo "$name: ${results[$name]}"
  done
  [ "${#results[@]}" -eq "${#sums[@]}" ] && break
  sleep 120
done

lines=""
while IFS= read -r name; do
  lines+="- [$name](https://www.virustotal.com/gui/file/${sums[$name]}): ${results[$name]:-still being scanned}"$'\n'
done < <(printf '%s\n' "${!sums[@]}" | sort)

notes=$(gh release view "$tag" --repo "$GITHUB_REPOSITORY" --json body --jq .body)
notes=${notes%%$'\n'"### Virus scans"*}
notes=${notes%"${notes##*[![:space:]]}"}
why="One or two engines out of about 70 sometimes flag the Windows installer or taleglass.exe. Those engines guess from a file's shape rather than finding anything known, and new programs without a paid signing certificate often get flagged. Every file here is built by GitHub Actions from this repository, and false positives are reported to the engines that raise them."
printf '%s\n\n### Virus scans\n\nEvery file above, scanned by VirusTotal:\n\n%s\n%s\n' "$notes" "$lines" "$why" > "$dir/notes.md"
gh release edit "$tag" --repo "$GITHUB_REPOSITORY" --notes-file "$dir/notes.md"
