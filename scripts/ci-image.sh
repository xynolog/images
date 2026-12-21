# The container images of ci-images.json, for a script that has set ROOT.
# Assign what it prints to a variable: a failure within a command's
# arguments ends no script.

# ci_image copy NAME: the reference of a pulled image's copy.
# ci_image built NAME: the reference of an image built once, which the engine
# has once this returns.
ci_image() {
  python3 -B "$ROOT/build-tools/ci-images.py" --root "$ROOT" "$1" "$2"
}
