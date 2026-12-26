#!/usr/bin/env bash
# file-system.sh DIRECTORY FLUSH_MS: an ext4 at DIRECTORY with the options a
# machine has unless somebody changes them. The runner's own is mounted so that
# a flush never reaches the drive's cache (nobarrier, data=writeback), which
# few others are. With FLUSH_MS over 0 it is on a device that takes so much
# more for each flush, and a millisecond more for each read and write.
set -euo pipefail
directory="$1" flush="$2"
truncate -s 14G "$RUNNER_TEMP/file-system.img"
device="$(sudo losetup --find --show "$RUNNER_TEMP/file-system.img")"
if ((flush > 0)); then
  sudo modprobe dm-delay
  echo "0 $(sudo blockdev --getsz "$device") delay $device 0 1 $device 0 1 $device 0 $flush" | sudo dmsetup create slower
  device=/dev/mapper/slower
fi
sudo mkfs.ext4 -q -E lazy_itable_init=0,lazy_journal_init=0 -N 2000000 "$device"
mkdir -p "$directory"
sudo mount "$device" "$directory"
sudo chown "$(id -u)" "$directory"
