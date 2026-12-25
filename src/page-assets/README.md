# What the Lettering step and Texture maker recipes are drawn with

These are nanoodle.com's own drawing modules, run in a local headless Chromium. They use no network and no model service.

| Path | What it is |
| --- | --- |
| `page.html` | Written for the executors. Starts one drawing and hands back a picture or an error text |
| `lettering/`, `righteous/` | Lettering and its fonts |
| `texture/` | The Texture maker, its recipes and its small network |

Everything except `page.html` and this file is a byte-identical copy from `vendor/` in https://github.com/nanoodlecom/nanoodle,
commit `de170133`. Do not edit the copies. In nanoodle-js, `node scripts/page-assets.mjs CHECKOUT` takes them again from a
checkout of that repository, and `--check` compares them. nanoodle-py and nanoodle-rs get this folder from
`conformance/sync.mjs` in nanoodle-js.

Licences: the code and the network are nanoodle's, under the MIT licence. The network was trained on CC0 1.0 images. The fonts
are under the SIL Open Font License, in `lettering/fonts/OFL.txt`. Its list of authors leaves out Righteous: Copyright (c) 2011 by
Brian J. Bonislawsky DBA Astigmatic (AOETI) (astigma@astigmatic.com), with Reserved Font Name "Righteous".
