# Synthetic audio fixtures

`stereo-tones.ogg` contains two seconds of generated 440 Hz and 660 Hz tones at
48 kHz. It contains no game audio. It was produced with:

```sh
ffmpeg -hide_banner -loglevel error -fflags +bitexact -f lavfi \
  -i 'aevalsrc=0.25*sin(2*PI*440*t)|0.125*sin(2*PI*660*t):s=48000:d=2' \
  -c:a libvorbis -q:a 2 -flags:a +bitexact -map_metadata -1 stereo-tones.ogg
```

The decoder regression compares every decoded PCM frame with the established
visitor path and checks that a known-length track is decoded only once.
The granule-disagreement case changes the final Ogg page's timestamp and CRC
while retaining its audio packets, so PCM remains identical even when the
container's declared duration differs from decoded packet durations.
