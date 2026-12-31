#!/bin/bash
# Prueba de principio a fin: crea una canción y genera con ella audio y vídeo
# en los dos diseños. Lleva golpes secos para que tenga que actuar el limitador. Uso: bash empaquetado/probar.sh <ruta de musika>
set -euo pipefail
musika=$(realpath "$1")
cd "$(mktemp -d)"
ffmpeg -v error -f lavfi -i "sine=f=110:d=6" -f lavfi -i "anoisesrc=d=6:c=pink:a=0.4" \
  -f lavfi -i "aevalsrc='0.9*lt(mod(t,0.5),0.002)':d=6" \
  -filter_complex "[0][1][2]amix=3,tremolo=f=2:d=0.5" -ac 2 -ar 44100 cancion.wav
for d in tocadiscos ondas; do
  "$musika" cancion.wav -s ambos --diseno $d --forzar-nivel -a "Proba Taldea" -t "Gaueko ñ $d" -o salida | tee registro
  grep -q "con limitador" registro
  video="salida/Proba Taldea - Gaueko ñ $d.mp4"
  ffprobe -v error -select_streams v -show_entries stream=codec_name,width,height -of csv=p=0 "$video" | tr -d '\r' | grep -x "h264,1920,1080"
  ffprobe -v error -show_entries format=duration -of csv=p=0 "$video" | grep -E "^6\."
  # Nivel y pico del audio: −14 LUFS y como mucho −1 dBTP.
  ffmpeg -hide_banner -i "salida/Proba Taldea - Gaueko ñ $d.wav" -af loudnorm=print_format=json -f null - 2>&1 | tr -d '\r' |
    awk -F'"' '/input_i"/{i=$4} /input_tp"/{t=$4} END{print "nivel",i,"pico",t; exit !(i>-14.3 && i<-13.7 && t<=-0.95)}'
done
echo "Todo bien."
