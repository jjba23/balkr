#!/usr/bin/env bash
# balkr -- a bar surface for GTK4 Wayland shells
#
# SPDX-License-Identifier: MIT
# Copyright © Josep Bigorra <jjbigorra@gmail.com>
#
# Install the program and the part it loads at run time: the (balkr config)
# settings language, the (balkr menu) corpus and the documentation.  A
# distribution recipe stages the same tree with --destdir, and a cross build
# names the binary it compiled with --binary.
set -euo pipefail
unset CDPATH

cd "$(dirname "${BASH_SOURCE[0]}")/.."
source_root=$PWD

usage() {
  cat <<'EOF'
Usage: scripts/install.sh [--prefix DIR] [--destdir DIR] [--binary PATH]
                          [--no-build]

  --prefix DIR   install prefix (default: /usr/local)
  --destdir DIR  staging root, as used by package recipes (or $DESTDIR)
  --binary PATH  install this balkr instead of building one
  --no-build     install the target/release/balkr already built
EOF
}

prefix=/usr/local
destdir=${DESTDIR:-}
binary=
build=1

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      prefix=$2
      shift 2
      ;;
    --prefix=*)
      prefix=${1#--prefix=}
      shift
      ;;
    --destdir)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      destdir=$2
      shift 2
      ;;
    --destdir=*)
      destdir=${1#--destdir=}
      shift
      ;;
    --binary)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      binary=$2
      build=0
      shift 2
      ;;
    --binary=*)
      binary=${1#--binary=}
      build=0
      shift
      ;;
    --no-build)
      build=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'install: unknown option %s\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ -n "$binary" ]]; then
  [[ $binary = /* ]] || binary=$source_root/$binary
else
  if [[ $build -eq 1 ]]; then
    cargo build --locked --release --bin balkr
  fi
  binary=$source_root/target/release/balkr
fi

[[ -x "$binary" ]] || {
  printf 'install: %s is missing; run without --no-build first\n' "$binary" >&2
  exit 1
}

if [[ -n "$destdir" ]]; then
  root=$destdir${prefix}
else
  root=$prefix
fi

install -Dm755 "$binary" "$root/bin/balkr"
# The settings language and the menu corpus are one directory, and the program
# reads (balkr menu) on every reload: staging one module and not the other
# would draw a bar whose global menu has nothing to fall back to.
install -d "$root/share/guile/site/3.0"
cp -R "$source_root/scheme/balkr" "$root/share/guile/site/3.0/balkr"
install -Dm644 "$source_root/README.org" "$root/share/doc/balkr/README.org"
install -Dm644 "$source_root/LICENSE" "$root/share/licenses/balkr/LICENSE"

printf 'installed balkr to %s/bin/balkr\n' "$root"
printf 'installed (balkr config) and (balkr menu) to %s\n' \
  "$root/share/guile/site/3.0/balkr"
