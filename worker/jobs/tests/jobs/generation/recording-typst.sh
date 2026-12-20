#!/bin/sh
# The `typst` program, with each source it is told to compile kept beside it,
# in order. A test runs this through a link of its own, in a directory that has
# a link named `typst` to the program itself. The compile of a source whose
# number a file named `held-<number>` has does not end while the file is there.
# The PDF of one whose number a file named `weight-<number>` has is made as many
# bytes long as the file says.
kept="${0%/*}"
if [ "$1" != compile ]; then
  exec "$kept/typst" "$@"
fi
nth="$(find "$kept" -name 'source-*' | wc -l)"
nth="$((nth))"
cp "$4" "$kept/source-$nth"
while [ -e "$kept/held-$nth" ]; do sleep 0.01; done
"$kept/typst" "$@" || exit
if [ -e "$kept/weight-$nth" ]; then
  truncate -s "$(cat "$kept/weight-$nth")" "$5"
fi
