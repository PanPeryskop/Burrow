#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
to="${1:?usage: packaging/update.sh 1.2.3}"
from="$(sed -n 's/^ *"version": "\(.*\)",$/\1/p' scoop/burrow.json)"
[ "$from" != "$to" ] || { echo "Already at $to"; exit 0; }
files=(winget/*.yaml scoop/burrow.json homebrew/burrow.rb aur/PKGBUILD)

sum() {
  local text
  text="$(curl -fsSL "https://github.com/PanPeryskop/Burrow/releases/download/v$1/$2.sha256")"
  [[ "$text" =~ ^[0-9a-f]{64} ]] || { echo "No checksum for $2 in $1" >&2; exit 1; }
  echo "${text:0:64}"
}

edits=()
for name in Burrow-windows-x64.exe Burrow-windows-arm64.exe Burrow-macos-arm64.dmg Burrow-linux-amd64.deb; do
  old="$(sum "$from" "$name")"
  new="$(sum "$to" "$name")"
  grep -q "$old" "${files[@]}" || { echo "The checksum of $name $from is not in the files" >&2; exit 1; }
  edits+=(-e "s/$old/$new/")
done
for file in "${files[@]}"; do
  sed "${edits[@]}" -e "/ManifestVersion\|schema/!s/${from//./\\.}/$to/g" "$file" > "$file.new"
  cat "$file.new" > "$file"
  rm "$file.new"
done
echo "$from -> $to"
