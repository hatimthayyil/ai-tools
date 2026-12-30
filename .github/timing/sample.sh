#!/usr/bin/env bash
# Twice a second: the time, /proc/stat's line for all CPUs, how long tasks waited for CPU, disk and
# memory (total microseconds), and the free memory.
while sleep 0.5; do
  read -r cpu </proc/stat
  read -r pc </proc/pressure/cpu
  read -r pi </proc/pressure/io
  read -r pm </proc/pressure/memory
  { read -r _; read -r _; read -r _ avail _; } </proc/meminfo
  echo "$EPOCHREALTIME $cpu ${pc##*=} ${pi##*=} ${pm##*=} $avail"
done
