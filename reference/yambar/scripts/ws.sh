#!/bin/sh
# Espacios de trabajo de niri para el monitor enfocado: wsN = 0 no existe, 1 existe, 2 activo
emit() {
  ws=$(niri msg -j workspaces 2>/dev/null) || return
  out=$(echo "$ws" | jq -r '(map(select(.is_focused))[0].output // .[0].output) as $o
    | map(select(.output==$o)) as $w
    | [range(1;6)] | map(. as $i | ($w | map(select(.idx==$i))[0]) as $x
        | "ws\($i)|int|\(if $x==null then 0 elif $x.is_active then 2 else 1 end)") | .[]')
  echo "$out"; echo
}
emit
niri msg -j event-stream 2>/dev/null | while read -r _; do emit; done
