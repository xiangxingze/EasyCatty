#!/usr/bin/env bash
# Fixed test program: never interpret network input as a shell command.
set -eu
export HOME="$PWD" PATH=/usr/bin LANG=C.UTF-8 TERM=xterm
printf 'EC_READY\n'
IFS= read -r message
printf 'EC_ECHO:%s\n' "$message"
IFS= read -r _
vim -Nu NONE -i NONE -n -X --noplugin -c 'call setline(1, "EC_VIM")'
printf 'EC_SHELL\n'
(
  for ((i=1; i<=320; i++)); do
    printf 'EC_COUNT:%s:%s:%s\n' "$$" "$BASHPID" "$i"
    sleep 1
  done
) &
wait "$!"
