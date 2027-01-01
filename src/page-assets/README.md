# What the lettering and motion steps, QR codes and Texture maker recipes are drawn with

These are nanoodle.com's own drawing modules, run in a local headless Chromium. They use no network and no model service.

| Path | What it is |
| --- | --- |
| `page.html` | Written for the executors. Starts one drawing and hands back a picture or an error text. Also [turns an SVG into pixels](#an-svg-as-pixels) |
| `vlettering.mjs` | Written for the executors. Connects the film of Video lettering with ffmpeg: [the addresses](#a-film-of-moving-letters) |
| `motion.mjs` | Written for the executors. Draws the films of [animations and transitions](#animations-and-transitions) |
| `film-out.mjs` | Written for the executors. How the pages of all these films hand over their pictures |
| `lettering/`, `righteous/` | Lettering, Video lettering (`card.mjs`, `film.mjs`, `film/`) and their fonts |
| `face/` | Eleven conditional ParticleGAN generators for Game speech, plus acoustic timing, spelling, lip motion and 18 individual gesture generators for Face Rig and Lip Sync 3D. See [credits](face/NOTICE.md). |
| `humanoid/net.mjs` | Three quantized ParticleGAN generators, their particles and PCA bases for Moveset. They cover travel, action and gesture. The recording list, credit and training scripts live in the website repository under `vendor/humanoid/` and `scripts/humanoid/`. |
| `motion/` | Particle backdrop, Animate 2D and both Transition image effects (`card.mjs`, `director.mjs`), the Patchling edit shared with Animated and Skeleton (`patch.mjs`), the seven scenes, and `plan.mjs`, which reads motion plans and sprite layouts |
| `qr/` | QR codes out of two colors, pictures, or materials that `texture/` grows: [the job](#a-qr-code). The executors draw the black and white look themselves |
| `texture/` | The Texture maker, its recipes and its two small networks: `texture-net.json` draws recipes of `v` 1 and 2, `texture-net-2.json` those of `v` 3 |
| `image-settings.json` | Settings of picture models that the catalog leaves out, made from `scripts/lib/image-settings.js` of the website. How to read it: "Settings that the catalog leaves out" in `docs/SPEC-engine.md` |

The data used in the Moveset project was obtained from [mocap.cs.cmu.edu](https://mocap.cs.cmu.edu/). The database was created with funding from NSF EIA-0196217.

Everything except `page.html`, `vlettering.mjs`, `motion.mjs`, `film-out.mjs`, `image-settings.json` and this file is a byte-identical copy from `vendor/` in https://github.com/nanoodlecom/nanoodle,
commit `59bbad2a` for lettering and `59bbad2a` for motion. Do not edit the copies. In nanoodle-js, `node scripts/page-assets.mjs CHECKOUT` takes them again from a
checkout of that repository, and `--check` compares them. nanoodle-py and nanoodle-rs get this folder from
`conformance/sync.mjs` in nanoodle-js.

## A QR code

`window.__nanoodle.run("qr", input)` answers with `{ value: { picture, note } }` or `{ error }`.

- `picture` is a JPEG as a `data:` URL. `note` is a sentence about the colors, or missing: report it as the warning `qr-colors`.
- `input` has the fields of the step by their names, and in `material`, `background` and `picture` the addresses of the wired pictures. The one on which the code lies, wired to `image`, is `picture`.

## An SVG as pixels

`window.__nanoodle.run(job, input)` has two jobs for this. Both answer with `{ value }` or `{ error }`, as the others do.

| Job | Input | Value |
| --- | --- | --- |
| `svgSize` | `svg` | `[width, height]`, the size a browser gives it |
| `svgPicture` | `svg`, `type`, `canvas`: `[width, height]`, `place`: `[left, top, width, height]` | a `data:` URL: an empty canvas on which the SVG was drawn at that place |

- `svg` is a `data:image/svg+xml;base64,` URL. With HTML inside, an SVG from a blob or from a server makes the canvas unreadable.
- `type` is `image/png`, or `image/jpeg` for quality 0.92 on black. Without one (`null`) it is a PNG when some of the picture is
  see-through, else a JPEG.
- An image element shows it, so no script in it runs and nothing is loaded for it.

## A film of moving letters

Chromium draws the pictures, and the executor reads the clip and writes the film with ffmpeg. The two meet on the page's own server. A job answers with `{ value }` or `{ error, code }`. Here `code` is the error code of the step, `media-failed` when nothing better fits.

| Job | Input | What it does |
| --- | --- | --- |
| `vletteringCheck` | `fields`: the settings whose value is known. `wired`: the names of the other ports that something is wired to | Refuses what the editor refuses before a run |
| `vlettering` | `fields`, and where wired `clip`, `background`, `material`, `audio` | Draws the film. It is done when the job is: there is no value |

- `background` and `material` are addresses on this server. An SVG is a `data:` URL, as above. Leave `background` out when there is a clip.
- `audio` is the address of a WAV, 48000 Hz, mono or stereo. 32-bit floats keep it exact. 181 seconds are enough.
- `clip` is `{ width, height, seconds, fps, sound, colors: { matrix, primaries, transfer } }`: the size as shown, the time until the last picture ends, the mean number of pictures a second, whether it has sound, and the colors in the words that ffprobe has for `color_space`, `color_primaries` and `color_transfer`, or nothing.

The page sends these requests, all POST:

| Address | Body | Answer |
| --- | --- | --- |
| `alive` | — | 204. At most one a second. At each tenth of the film it is `alive?percent=30` |
| `clip?fps=30` | — | 200 and the clip from its start as raw pictures of the size in `clip`, `I420` with limited range, one after the other at this even rate. Sides may be odd: the color planes are rounded up. The page reads as it draws, and closes the request when it has enough: stop reading the clip then. It may ask again. After the last picture it goes on with that one |
| `sound` | the wired song, cut and faded: 48000 Hz, 32-bit floats, left and right in turn | 204. Once, before the first picture |
| `film?width=1280&height=720&fps=30&picture=0` | one picture, counted from 0: RGBA, 4 × width × height bytes | 204, and only when ffmpeg has taken it, so that pictures do not pile up |

This holds for all films:

- Answer a POST only when its `Origin` is this server's own `http://127.0.0.1:PORT`, and with 404 otherwise. Any other website that is open on the computer could send one.
- Requests overlap: the clip is still on its way while pictures and signs of life arrive.
- Each request is a sign of life. Stop when none came for two minutes. While a picture is not taken, or does not come, the page is silent.
- Pictures come in order, one request at a time. The film ends with the job, not with a request.
- On a busy computer Chromium now and then drops a request before its body is out. Then the page sends the same picture once more. Go on after the bytes that ffmpeg has already, also when they are all of them, and take nothing more from the request that broke off.
And this for the moving letters:

- The sound of the clip never passes through the page. It is up to the executor.
- `film.mjs` slows down much without a graphics chip. `vlettering.mjs` replaces two pieces of its shader by faster ones with the same result. When the website changes those pieces, a test in nanoodle-js fails.

## Animations and transitions

The job `motion` draws the film of a `particles`, `animate2d` or `transitionimage` step. On `transitionimage`, `fields.effect` chooses `particlemorph` or `inktransition`. It answers with `{ value }` or `{ error, code }` as above. It sends `alive` and `film`.

- `input` has the step `type`, its settings in `fields`, and the addresses of its wired pictures on this server. An SVG is a `data:` URL, as above.
- For image transitions, `image` is the start and `image2` is the destination. Each can be omitted independently. For Animate 2D, `image` is the subject. Animate 2D and Particle backdrop can take a `background` picture.
- What the executor refuses before the run comes from the same modules: `readParticles` in `motion/particles.mjs`, `readPlan`, `readTransitionPlan` and `readLayout` in `motion/plan.mjs`, and `movie` and `blocked` in `motion/card.mjs`. They need no page.
- `motion.mjs` has every canvas painted by the processor. Chromium otherwise paints as if there was a graphics chip, and without one a picture takes seconds. The pictures are the same.

## Licences

The code and the network are nanoodle's, under the MIT licence. The network was trained on CC0 1.0 images. The fonts
are under the SIL Open Font License, in `lettering/fonts/OFL.txt`. The finishes in
`lettering/film/` carry cut-down fonts of their own, under the same licence. `lettering/film/notices.json` names them and their
authors, and holds the MIT licence of ParticleGAN, which painted the colors. The code writer
in `qr/qr.mjs` is derived from Project Nayuki's QR Code generator library, also under the MIT licence. The notice is in the file. `makers/page.html` contains Patchling, under the MIT licence of 255BITS,
which stands at its top.
