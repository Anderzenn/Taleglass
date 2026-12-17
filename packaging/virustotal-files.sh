#!/usr/bin/env bash
# Scans the given files on VirusTotal one by one and prints each result (and, on GitHub
# Actions, adds them to the run's summary). Used to find which part of a download an
# antivirus engine objects to. Needs VT_API_KEY.
set -euo pipefail
api=https://www.virustotal.com/api/v3
# The free API allows 4 requests a minute.
vt() { sleep 16; curl -s -H "x-apikey: $VT_API_KEY" "$@"; }

declare -A sums
for f in "$@"; do
  name=$(basename "$f")
  sum=$(sha256sum "$f" | cut -d' ' -f1)
  sums[$name]=$sum
  if [ "$(vt -o /dev/null -w '%{http_code}' "$api/files/$sum")" != 200 ]; then
    if [ "$(wc -c < "$f")" -gt 32000000 ]; then
      url=$(vt "$api/files/upload_url" | jq -r .data)
    else
      url="$api/files"
    fi
    vt -f -F "file=@$f" "$url" > /dev/null
  fi
  echo "Sent $name ($sum)"
done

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
    who=$(jq -r '[.data.attributes.last_analysis_results | to_entries[]
      | select(.value.category == "malicious" or .value.category == "suspicious")
      | "\(.key): \(.value.result)"] | join(", ")' <<<"$report")
    results[$name]="flagged by $flagged of $total engines${who:+ ($who)}"
  done
  [ "${#results[@]}" -eq "${#sums[@]}" ] && break
  sleep 120
done

out="| File | Result |"$'\n'"| --- | --- |"$'\n'
while IFS= read -r name; do
  out+="| [$name](https://www.virustotal.com/gui/file/${sums[$name]}) | ${results[$name]:-still being scanned} |"$'\n'
done < <(printf '%s\n' "${!sums[@]}" | sort)
printf '%s' "$out"
[ -n "${GITHUB_STEP_SUMMARY:-}" ] && printf '### VirusTotal, file by file\n\n%s' "$out" >> "$GITHUB_STEP_SUMMARY"
exit 0
