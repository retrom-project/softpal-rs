# Regression fixtures

## Variable font regression fixtures

`regular-weight-variable.ttf` and `regular-weight-latin-variable.ttf` are small
subsets of the public Noto Sans SC variable font pinned by the browser builder:
Google Fonts commit `a85815a42757630ce188fdad368c2dfc444d4773`, original SHA-256
`a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da`.
The first keeps U+0041 and U+4E2D; the second keeps only U+0041 to exercise
per-glyph secondary fallback. Both retain the original weight axis whose
default is 100, and the real outlines at regular weight 400. The font is licensed
under the SIL Open Font License in `FONT-OFL.txt`; no game resources are included.
They were generated with fontTools 4.60.1's `subset.Subsetter`, populated with
those Unicode values and `recalc_timestamp=False`.

The constructor regressions compare the actual text and outline rasterization
against an independently selected regular instance, also checking static-face
preservation and repeated primary-face replacement.

## Generated audio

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
