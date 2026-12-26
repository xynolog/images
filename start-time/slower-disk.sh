#!/usr/bin/env bash
# slower-disk.sh DIRECTORY FLUSH_MS: a file system at DIRECTORY on a device
# that takes a millisecond more for each read and write than the runner's own
# disk, and FLUSH_MS more for each flush.
set -euo pipefail
directory="$1" flush="$2"
sudo modprobe dm-delay || { sudo apt-get update -qq && sudo apt-get install --yes -qq "linux-modules-extra-$(uname -r)" && sudo modprobe dm-delay; }
truncate -s 6G "$RUNNER_TEMP/slower.img"
device="$(sudo losetup --find --show "$RUNNER_TEMP/slower.img")"
echo "0 $(sudo blockdev --getsz "$device") delay $device 0 1 $device 0 1 $device 0 $flush" | sudo dmsetup create slower
sudo mkfs.ext4 -q -E lazy_itable_init=0,lazy_journal_init=0 -N 1500000 /dev/mapper/slower
mkdir -p "$directory"
sudo mount /dev/mapper/slower "$directory"
sudo chown "$(id -u)" "$directory"
