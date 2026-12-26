#!/bin/sh
# image-names.sh — every image this repository builds, on one line: the
# Makefile's IMAGE_NAMES.
#
# The Makefile is the one place they are named. This reads the variable through
# a one-target makefile on stdin, which prints it and runs nothing of the
# Makefile's own. A Makefile that names no image fails.
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
images=$(printf 'print-names:\n\t@echo $(IMAGE_NAMES)\n' | make -s --no-print-directory -C "$ROOT" -f Makefile -f - print-names)
if [ -z "$images" ]; then
  echo "image-names.sh: the Makefile's IMAGE_NAMES names no image" >&2
  exit 1
fi
echo "$images"
