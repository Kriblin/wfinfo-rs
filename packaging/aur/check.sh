#!/usr/bin/env bash
# Check the AUR PKGBUILDs before a release publishes them.
# Usage: packaging/aur/check.sh [linux-binary]
#
# Always: each PKGBUILD is valid shell, makepkg can read it (as for .SRCINFO) and namcap finds
# no error in it.
# With the release binary: every shared library it needs comes from a package in `depends` of
# both PKGBUILDs. The source package links the same libraries, and Tesseract on top.
#
# Needs Arch Linux with makepkg and namcap; with a binary also readelf (binutils) and the pacman
# files database (`pacman -Fy`). Not as root: makepkg refuses to run.
set -euo pipefail

binary=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
pkgs=(wfinfo-rs wfinfo-rs-bin)
failed=0

fail() {
  echo "error: $*" >&2
  failed=1
}

needed=()
if [[ -n "$binary" ]]; then
  [[ -f "$binary" ]] || { echo "error: no binary at ${binary}" >&2; exit 1; }
  mapfile -t needed < <(readelf -d "$binary" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
  [[ ${#needed[@]} -gt 0 ]] || { echo "error: ${binary} needs no shared library?" >&2; exit 1; }
fi

for pkg in "${pkgs[@]}"; do
  echo "==> ${pkg}"
  pkgbuild="${here}/${pkg}/PKGBUILD"
  bash -n "$pkgbuild" || { fail "${pkg}: PKGBUILD is not valid shell"; continue; }
  srcinfo=$(cd "${here}/${pkg}" && makepkg --printsrcinfo) \
    || { fail "${pkg}: makepkg cannot read the PKGBUILD"; continue; }

  # namcap prints one line per finding: "PKGBUILD (<pkg>) E: ..." for errors, W: for warnings.
  findings=$(namcap "$pkgbuild" || true)
  [[ -z "$findings" ]] || echo "$findings"
  if grep -q ' E: ' <<<"$findings"; then
    fail "${pkg}: namcap reports errors"
  fi

  mapfile -t depends < <(awk '$1 == "depends" { print $3 }' <<<"$srcinfo")
  for lib in "${needed[@]}"; do
    # "repo/package" of every package with the library; an unknown library has none.
    mapfile -t owners < <(pacman -Fq "/usr/lib/${lib}" | sed 's|.*/||' | sort -u)
    if [[ ${#owners[@]} -eq 0 ]]; then
      fail "${pkg}: no package has ${lib}, which the binary needs"
      continue
    fi
    found=0
    for owner in "${owners[@]}"; do
      for dep in "${depends[@]}"; do
        [[ "$dep" == "$owner" ]] && found=1
      done
    done
    if [[ $found -eq 0 ]]; then
      fail "${pkg}: the binary needs ${lib} from ${owners[*]}, which is not in depends"
    fi
  done
done

if [[ $failed -ne 0 ]]; then
  exit 1
fi
if [[ -n "$binary" ]]; then
  echo "PKGBUILDs are fine and cover the ${#needed[@]} libraries of ${binary}"
else
  echo "PKGBUILDs are fine"
fi
