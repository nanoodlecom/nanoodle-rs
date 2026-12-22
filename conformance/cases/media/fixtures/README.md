Small files the media cases need and the runner cannot make itself.

- `ramp.mp4`: 10 grey pictures at 10 per second, 32x32. Picture n has luma 26 + 20n, so its colour tells its number. No sound, no B-frames.
- `ramp-sound.mp4`: the same with B-frames and a 1 s tone. `ramp-long-sound.mp4`: 1 s of picture, 2 s of sound.
- `ramp-vfr.mp4`: 8 pictures at 0, 0.1, 0.2, 1.0, 1.1, 1.2, 1.3 and 1.4 s.
- `one-frame.mp4`: one white picture. `rotated.mp4`: stored 32x16, shown 16x32.
- `even.webm` (32x32), `odd.webm` (33x31), `no-duration.webm` (no length in the header): VP8, 1 s, orange.
- `level-f64.wav`, `level-s24.wav`, `level-extensible.wav`: 0.1 s at 16 kHz, every sample -0.125. As 16-bit samples in base64 that is `APAA8ADw` over and over.
- `silence-then-level.wav`: 0.1 s of zeros, then 0.1 s of -0.125. `cut-short.wav`: the header says 0.5 s, 0.25 s is there.
- `tone.mp3`: 1 s, 440 Hz.
- `two-tone.jpg`: 20x10, red left, blue right. `turned.jpg`: the same with camera rotation tag 6, so red is at the top.
- `tower.gltf`: part `base` (red, 4x1x2) and part `tower` (blue, 1x3x1) on its right. Clip `slide` moves the tower 2.5 to the left in 1 s.
- `splat.ply`: two Gaussian splats, one above the other along z.
