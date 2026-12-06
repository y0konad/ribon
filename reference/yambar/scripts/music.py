#!/usr/bin/env python3
"""Modulo de musica para yambar (protocolo script).
- Prefiere el reproductor que suena; anti-anuncio usando el titulo de la pestana de YouTube.
- Al cambiar de cancion, primero resuelve el titulo y luego anima un 'tambor de revolver':
  cada letra gira recorriendo su alfabeto en secuencia y se detiene en su caracter, de izquierda a derecha.
"""
import json, subprocess, sys, time, re

LOWER = "abcdefghijklmnopqrstuvwxyz"
UPPER = LOWER.upper()
DIGIT = "0123456789"
FRAME = 0.035          # segundos por fotograma
START_STOP = 5         # fotograma en que se detiene la 1a letra
STEP = 1               # fotogramas extra por cada letra siguiente
MAX_ANIM_CHARS = 40    # solo las primeras N letras giran (acota la duracion)

def run(*cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=3).stdout.strip()
    except Exception:
        return ""

def current():
    playing = paused = None
    for p in run("playerctl", "-l").splitlines():
        st = run("playerctl", "-p", p, "status")
        if st == "Playing" and not playing: playing = p
        elif st == "Paused" and not paused: paused = p
    p, state = (playing, 1) if playing else (paused, 2) if paused else (None, 0)
    if not p:
        return 0, ""
    title = run("playerctl", "-p", p, "metadata", "--format", "{{title}}")
    artist = run("playerctl", "-p", p, "metadata", "--format", "{{artist}}")
    text = f"{title} - {artist}" if artist else title
    if p.startswith("chromium") and state == 1:
        try:
            wins = json.loads(run("niri", "msg", "-j", "windows") or "[]")
            for w in wins:
                t = w.get("title", "")
                if w.get("app_id") == "helium" and t.endswith(" - YouTube - Helium"):
                    yt = re.sub(r"^\(\d+\) ", "", t[: -len(" - YouTube - Helium")])
                    if yt and yt != title:
                        text = yt          # durante un anuncio: titulo real del video
                    break
        except Exception:
            pass
    return state, text

def emit(state, text):
    sys.stdout.write(f"state|int|{state}\ntrack|string|{text}\n\n")
    sys.stdout.flush()

def alphabet(ch):
    for a in (LOWER, UPPER, DIGIT):
        if ch in a:
            return a
    return None

def spin(state, text):
    """Fotogramas del tambor: cada letra recorre su alfabeto y llega a su caracter en su fotograma de parada."""
    n = min(len(text), MAX_ANIM_CHARS)
    stops = [START_STOP + i * STEP for i in range(n)]
    last = max(stops) if stops else 0
    for f in range(last + 1):
        out = []
        for i, ch in enumerate(text):
            a = alphabet(ch) if i < n else None
            if a is None or f >= stops[i]:
                out.append(ch)
            else:
                out.append(a[(a.index(ch) - (stops[i] - f)) % len(a)])
        emit(state, "".join(out))
        time.sleep(FRAME)

def main():
    shown = None
    while True:
        state, text = current()
        if text != shown:
            if state and text:
                spin(state, text)
            shown = text
        emit(state, text)
        time.sleep(1.0)

if __name__ == "__main__":
    main()
