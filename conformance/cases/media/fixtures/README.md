Small files the media cases need and the runner cannot make itself.

- `block.glb`: one orange 1 × 2 × 0.5 block, made with the local Build 3D kit. Its origin is at its feet. No bones or clips.
- `jaw.glb` uses the same block with a single `jawOpen` morph that lowers its bottom edge by 18% of the local y coordinate. Its Face Rig v1 binds that morph on node 0. It has no sound or speech clip.
- `ramp.mp4`: 10 grey pictures at 10 per second, 32x32. Picture n has luma 26 + 20n, so its colour tells its number. No sound, no B-frames.
- `ramp-sound.mp4`: the same with B-frames and a 1 s tone. `ramp-long-sound.mp4`: 1 s of picture, 2 s of sound.
- `strange-sound.mp4`: 2 red pictures at 5 per second, 32x32, and a sound track in a format that nobody knows (`zzzz`).
- `ramp-vfr.mp4`: 8 pictures at 0, 0.1, 0.2, 1.0, 1.1, 1.2, 1.3 and 1.4 s.
- `ramp-cut.mp4`: `ramp.mp4` with an edit list that ends it after 0.5 s. Pictures 5 to 9 are in the file but are not shown.
- `recorded.webm`: the same 10 greys, recorded by Chrome (VP8) at 0, 0.175, 0.226, 0.439, 0.499, 0.533, 0.628, 0.778, 0.82 and 0.895 s. It states no frame rate, and a length that ends where the last picture starts.
- `screen.mp4`: black, a picture a second for 4 s and then 15 more at 30 per second. The last one (4.467 s) is white and the one 0.1 s before it is grey, luma 126. `slow-end.mp4`: black, 15 pictures at 30 per second and then one a second. The last one, at 5 s, is white. The file states 3.1 s.
- `stream.mkv`: 10 pictures at 10 per second and a tone, written to a stream, so no length is stated. The last picture is white, the others are black.
- `unknown-sound.mp4`: 2 grey pictures at 10 per second, and AAC sound under the made-up name `zzzz`, which no program can read.
- `one-frame.mp4`: one white picture. `rotated.mp4`: stored 32x16, shown 16x32. `turned-hd.mp4`: stored 1280x720, shown 720x1280, in one color, #c02040 by the rules of BT.709. It does not name its colors.
- `pictures-late.mp4`: a sound of 2.5 s, every sample 0.25, and 20 red pictures at 10 per second that start at 0.5 s.
- `even.webm` (32x32), `odd.webm` (33x31), `no-duration.webm` (no length in the header): VP8, 1 s, orange.
- `level-f64.wav`, `level-s24.wav`, `level-extensible.wav`: 0.1 s at 16 kHz, every sample -0.125. As 16-bit samples in base64 that is `APAA8ADw` over and over.
- `silence-then-level.wav`: 0.1 s of zeros, then 0.1 s of -0.125. `cut-short.wav`: the header says 0.5 s, 0.25 s is there.
- `tone.mp3`: 1 s, 440 Hz. `low-tone.mp3`: 0.5 s at 24 kHz, 50 Hz, loudest sample 0.25.
- `two-tone.jpg`: 20x10, red left, blue right. `turned.jpg`: the same with camera rotation tag 6, so red is at the top.
- `tower.gltf`: part `base` (red, 4x1x2) and part `tower` (blue, 1x3x1) on its right. Clip `slide` moves the tower 2.5 to the left in 1 s.
- `splat.ply`: two Gaussian splats, one above the other along z.

- `standing.glb` and `standing-rig.glb` show the same original block figure before and after Skeleton. The source has 14 boxes, separate arms and legs, an offset parent, and inert Build 3D metadata. The second file lets the local-only test run without a chat.
- `standing-gloves.glb` is a 1,800-triangle reduction of Burr, an original goblin reconstructed with TripoSG (seed 5297). He stands at a slight angle. The sleeves obscure the armpits and the long gloves reach past the tops of the thighs. There is no skin, texture or animation.
- `standing-trousers.glb` is a 1,800-triangle reduction of Fenn, an original goblin reconstructed with TripoSG (seed 6853). The cuffs hang alongside the hip and the trousers join above the knees. There is no skin, texture or animation.
- `circuit-kit.mjs` answers as the circuit kit does, without an engine. Comments in the code it gets say how a check ends. It shows that an executor asks the kit and treats its answers right, not that a board is good.
