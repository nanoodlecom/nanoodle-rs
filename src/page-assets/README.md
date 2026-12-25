# What the Lettering step, QR codes and Texture maker recipes are drawn with

These are nanoodle.com's own drawing modules, run in a local headless Chromium. They use no network and no model service.

| Path | What it is |
| --- | --- |
| `page.html` | Written for the executors. Starts one drawing and hands back a picture or an error text. Also [turns an SVG into pixels](#an-svg-as-pixels) |
| `lettering/`, `righteous/` | Lettering and its fonts |
| `qr/` | QR codes, grown out of two materials with `texture/`. The executors draw the black and white look themselves |
| `texture/` | The Texture maker, its recipes and its small network |

Everything except `page.html` and this file is a byte-identical copy from `vendor/` in https://github.com/nanoodlecom/nanoodle,
commit `53f43139`. Do not edit the copies. In nanoodle-js, `node scripts/page-assets.mjs CHECKOUT` takes them again from a
checkout of that repository, and `--check` compares them. nanoodle-py and nanoodle-rs get this folder from
`conformance/sync.mjs` in nanoodle-js.

## An SVG as pixels

`window.__nanoodle.run(job, input)` has two jobs for this. Both answer with `{ value }` or `{ error }`, as the others do.

| Job | Input | Value |
| --- | --- | --- |
| `svgSize` | `svg` | `[width, height]`, the size a browser gives it |
| `svgPicture` | `svg`, `type`, `canvas`: `[width, height]`, `place`: `[left, top, width, height]` | a `data:` URL: an empty canvas on which the SVG was drawn at that place |

- `svg` is a `data:image/svg+xml;base64,` URL. With HTML inside, an SVG from a blob or from a server makes the canvas unreadable.
- `type` is `image/png`, or `image/jpeg` for quality 0.92 on black.
- An image element shows it, so no script in it runs and nothing is loaded for it.

## Licences

The code and the network are nanoodle's, under the MIT licence. The network was trained on CC0 1.0 images. The fonts
are under the SIL Open Font License, in `lettering/fonts/OFL.txt`. The code writer in `qr/qr.mjs` is derived from Project
Nayuki's QR Code generator library, under the MIT licence. The notice is in the file.
