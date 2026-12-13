#!/usr/bin/env bash
# Prints the newest GLIBC symbol version each ELF file in a bundle needs, and fails when
# any needs more than the documented minimum (README: "Minimum glibc").
#
#   .github/scripts/check-glibc.sh <bundle_dir_or_archive> [max_version]
#
# max_version defaults to 2.28, the glibc of the manylinux_2_28 build image.
set -euo pipefail

INPUT="${1:?usage: check-glibc.sh <bundle_dir_or_archive> [max_version]}"
MAX="${2:-2.28}"

command -v objdump >/dev/null 2>&1 || { echo "check-glibc: objdump (binutils) is required" >&2; exit 1; }

dir="$INPUT"
if [ -f "$INPUT" ]; then
  dir="$(mktemp -d)"
  trap 'rm -rf "$dir"' EXIT
  tar -xzf "$INPUT" -C "$dir"
fi

newest() { sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1; }

overall=""
failed=0
while IFS= read -r -d '' file; do
  [ "$(head -c 4 "$file" | od -An -tx1 | tr -d ' \n')" = 7f454c46 ] || continue
  need="$(objdump -T "$file" 2>/dev/null | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/^GLIBC_//' | sort -u | newest || true)"
  [ -n "$need" ] || continue
  printf '  %-8s %s\n' "$need" "${file#"$dir"/}"
  overall="$(printf '%s\n%s\n' "$overall" "$need" | sed '/^$/d' | newest)"
  if [ "$(printf '%s\n%s\n' "$need" "$MAX" | newest)" != "$MAX" ]; then
    echo "error: ${file#"$dir"/} needs GLIBC_${need}, above the supported minimum ${MAX}" >&2
    failed=1
  fi
done < <(find "$dir" -type f -print0 | sort -z)

[ -n "$overall" ] || { echo "check-glibc: no dynamically linked ELF files under $INPUT" >&2; exit 1; }
echo "Newest GLIBC symbol version required by the bundle: ${overall} (supported minimum: ${MAX})"
exit "$failed"
