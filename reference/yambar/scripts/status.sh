#!/bin/sh
# Un solo script para toda la isla derecha: net, vol, msg, fecha y hora (ingles, mayusculas)
while :; do
  if nmcli -t -f STATE general 2>/dev/null | grep -q '^connected'; then net=LINK; else net=DOWN; fi
  out=$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null)
  case "$out" in *MUTED*) vol=MUTE;; *) vol="$(echo "$out" | awk '{printf "%d", $2*100}')%";; esac
  msg=$(makoctl list 2>/dev/null | grep -c '^Notification')
  date=$(LC_ALL=C date '+%a %d %b %y' | tr '[:lower:]' '[:upper:]')
  time=$(LC_ALL=C date '+%-I:%M %p')
  printf 'net|string|%s\nvol|string|%s\nmsg|string|%s\ndate|string|%s\ntime|string|%s\n\n' "$net" "$vol" "$msg" "$date" "$time"
  sleep 3
done
