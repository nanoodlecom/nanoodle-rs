//! What `page-assets/page.html` makes in Chromium. With the website's own
//! drawing modules: the words of a Lettering step cut from cloth, a QR code
//! grown from two materials, and the picture of a Texture maker recipe. By
//! itself: an SVG as pixels. Video lettering and local motion steps share
//! the renderer in [`crate::local_media::film`].

use crate::chromium::{assets, with_chromium, Answer, File, Page, Session, Site};
use crate::inputs::Inputs;
use crate::lettering::{NO_WORDS, TOO_MANY_LETTERS};
use crate::local_media::TempDir;
use crate::media::{bytes_to_data_url, media_bytes_within, sniff_mime};
use crate::nodes::NodeOutcome;
use crate::once::Once;
use crate::unset::js_trim;
use crate::values::{compact_json, js_string, object};
use crate::{drawing_turns, ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

static PAGE: Site = Site {
    assets: assets!("page-assets":
        "page.html", "vlettering.mjs", "lettering/lettering.mjs", "lettering/card.mjs", "lettering/film.mjs", "lettering/picker.mjs",
        "texture/texture.mjs", "texture/recipe.mjs", "texture/texture-net.json", "texture/texture-net-2.json", "qr/qr.mjs",
        "film-out.mjs", "motion.mjs", "motion/card.mjs", "motion/plan.mjs", "motion/director.mjs", "motion/patch.mjs", "motion/particles.mjs", "motion/sea.mjs",
        "motion/butterfly.mjs", "motion/ink.mjs", "motion/morph.mjs",
        "motion/aurora.mjs", "motion/current.mjs", "motion/galaxy.mjs", "motion/meadow.mjs", "motion/petals.mjs", "motion/rain.mjs", "motion/stars.mjs",
        "lettering/film/aurora.json", "lettering/film/candycane.json", "lettering/film/chrome.json", "lettering/film/cloud.json",
        "lettering/film/fire.json", "lettering/film/fireflies.json", "lettering/film/fireworks.json", "lettering/film/glitch.json",
        "lettering/film/gold.json", "lettering/film/koi.json", "lettering/film/lightpen.json", "lettering/film/marquee.json",
        "lettering/film/neon.json", "lettering/film/notices.json", "lettering/film/petals.json", "lettering/film/snow.json",
        "lettering/film/stardust.json", "lettering/film/swings.json", "lettering/film/tiles.json", "lettering/film/train.json",
        "lettering/fonts/abril-fatface-latin.woff2", "lettering/fonts/abril-fatface-latin-ext.woff2",
        "lettering/fonts/alfa-slab-one-latin.woff2", "lettering/fonts/alfa-slab-one-latin-ext.woff2",
        "lettering/fonts/fredoka-latin.woff2", "lettering/fonts/fredoka-latin-ext.woff2", "lettering/fonts/graduate-latin.woff2",
        "lettering/fonts/pacifico-latin.woff2", "lettering/fonts/pacifico-latin-ext.woff2",
        "lettering/fonts/pirata-one-latin.woff2", "lettering/fonts/pirata-one-latin-ext.woff2",
        "lettering/fonts/rye-latin.woff2", "lettering/fonts/rye-latin-ext.woff2",
        "righteous/righteous-latin.woff2", "righteous/righteous-latin-ext.woff2",
    ),
    page: "/page.html",
    api: "__nanoodle",
    failure: "the page failed",
};

/// The page, open for one step after another. Its folder goes after it.
pub(crate) struct Drawer {
    page: Page,
    _folder: TempDir,
}

impl Drawer {
    pub(crate) fn open(session: &Session, files: Vec<File>, answer: Option<Answer>) -> Result<Drawer> {
        let folder = TempDir::new()?;
        Ok(Drawer { page: session.open(&folder, &PAGE, files, answer)?, _folder: folder })
    }

    pub(crate) fn run(&mut self, job: &str, input: impl Into<Value>) -> Result<Value> {
        let call = format!("window.__nanoodle.run({}, {})", Value::from(job), compact_json(&input.into()));
        let mut answer = self.page.evaluate_promise(&call)?;
        let Some(why) = answer["error"].as_str() else { return Ok(answer["value"].take()) };
        let named = ErrorCode::ALL.iter().copied().find(|code| answer["code"] == code.as_str());
        let code = named.unwrap_or(match why {
            NO_WORDS => ErrorCode::MissingInput,
            TOO_MANY_LETTERS => ErrorCode::InvalidInput,
            _ => ErrorCode::MediaFailed,
        });
        Err(NanoodleError::with_code(code, why))
    }

    /// Run a job that makes a picture.
    fn draw(&mut self, job: &str, input: impl Into<Value>) -> Result<String> {
        picture(self.run(job, input)?)
    }
}

fn picture(made: Value) -> Result<String> {
    match made {
        Value::String(picture) => Ok(picture),
        _ => Err(NanoodleError::with_code(ErrorCode::MediaFailed, "the page made no picture")),
    }
}

/// An SVG as a `data:` URL of type `mime`, None for a PNG when some of it is
/// see-through and a JPEG when nothing is. `plan`
/// gets the size a browser gives the SVG. It answers with the size of the
/// picture, and where on it the SVG goes: left, top, width and height.
pub(crate) fn draw_svg(bytes: &[u8], mime: Option<&str>, plan: impl FnOnce((u32, u32)) -> Result<((u32, u32), [f64; 4])>) -> Result<String> {
    with_chromium("SVG drawing", |session| {
        let svg = bytes_to_data_url(bytes, Some("image/svg+xml"));
        let mut drawer = Drawer::open(session, Vec::new(), None)?;
        let own = drawer.run("svgSize", json!({ "svg": svg }))?;
        let side = |at: usize| own[at].as_u64().and_then(|side| u32::try_from(side).ok()).unwrap_or(u32::MAX);
        let ((width, height), place) = plan((side(0), side(1)))?;
        drawer.draw("svgPicture", json!({ "svg": svg, "type": mime, "canvas": [width, height], "place": place }))
    })
}

/// Put these pictures among the `files` of the page, and where they are into
/// its `input`.
pub(crate) fn pictures_for<'u>(
    session: &Session, pictures: impl IntoIterator<Item = (&'static str, Option<&'u str>)>, files: &mut Vec<File>, input: &mut Map<String, Value>,
) -> Result<()> {
    for (name, url) in pictures {
        let Some(url) = url else { continue };
        let what = if name == "picture" { "the picture" } else { &format!("the {name} picture") };
        let bytes = media_bytes_within(url, what, session.time_left())?;
        // Chromium looks at the bytes of every picture but an SVG. From an
        // address, an SVG with HTML inside makes the drawing unreadable.
        let at = match sniff_mime(&bytes) {
            svg @ "image/svg+xml" => bytes_to_data_url(&bytes, Some(svg)),
            mime => {
                files.push((format!("/{name}"), mime, bytes));
                format!("/{name}")
            }
        };
        input.insert(name.into(), at.into());
    }
    Ok(())
}

/// The words, cut from the picture on `material` and sewn on the one on
/// `background`, or on and from cloth of the step's colors. A PNG when the
/// backing is transparent and there is no background, else a JPEG.
pub(crate) fn run_lettering(node: &Node, inputs: &Inputs) -> Result<NodeOutcome> {
    let input = settings(node, &["text", "x", "y", "color", "backgroundColor"], &["font", "finish", "backing", "shape"]);
    let pictures = ["material", "background"].map(|port| (port, inputs.text(port)));
    let made = draw_with("lettering", "lettering", input, pictures)?;
    Ok(NodeOutcome::Done(object("image", picture(made)?)))
}

/// The QR code for the step's text, grown from the materials of its look or
/// made of what the step has of its own, on the picture when there is one.
/// With a remark on its colors, if there is one.
pub(crate) fn draw_qr(node: &Node, inputs: &Inputs) -> Result<(String, Option<String>)> {
    let input = settings(node, &["text", "codeTexture", "codeColor", "backTexture", "backColor", "seed"], &["look", "place"]);
    let pictures = [("picture", "image"), ("material", "material"), ("background", "background")].map(|(name, port)| (name, inputs.text(port)));
    let mut made = draw_with("qr", "QR code", input, pictures)?;
    let note = made["note"].as_str().filter(|note| !note.is_empty()).map(str::to_owned);
    Ok((picture(made["picture"].take())?, note))
}

/// These fields of the step as they are, and these `options` as the drawing
/// modules spell them.
fn settings(node: &Node, fields: &[&str], options: &[&str]) -> Map<String, Value> {
    let plain = fields.iter().filter_map(|field| Some(((*field).to_owned(), node.fields.get(*field)?.clone())));
    plain.chain(options.iter().map(|field| ((*field).to_owned(), word(node.fields.get(*field)).into()))).collect()
}

/// An option as the drawing modules spell it.
pub(crate) fn word(value: Option<&Value>) -> String {
    js_trim(&value.map(js_string).unwrap_or_default()).to_lowercase()
}

/// Run a job of the page whose `pictures` it loads by name.
fn draw_with<'u>(
    job: &str, step: &'static str, mut input: Map<String, Value>, pictures: impl IntoIterator<Item = (&'static str, Option<&'u str>)>,
) -> Result<Value> {
    let _turn = drawing_turns::wait()?;
    with_chromium(step, |session| {
        let mut files = Vec::new();
        pictures_for(session, pictures, &mut files, &mut input)?;
        Drawer::open(session, files, None)?.run(job, input)
    })
}

/// The pictures of recipes, so that the steps of a run draw equal ones once.
#[derive(Default)]
pub(crate) struct Drawings(Once<Result<String>>);

impl Drawings {
    /// The picture of a plain recipe.
    pub fn picture(&self, recipe: Value) -> Result<String> {
        self.0.get(compact_json(&recipe), || {
            let _turn = drawing_turns::wait()?;
            with_chromium("texture recipe", |session| Drawer::open(session, Vec::new(), None)?.draw("texture", recipe))
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chromium;
    use crate::qr_code::{contents, squares};
    use crate::stop::{self, CancelToken, Stop};
    use crate::texture_recipe::texture_recipe;

    fn recipe() -> Value {
        json!({"v": 1, "a": 50, "b": -1, "mix": 0, "seed": 1, "size": 256})
    }

    /// The page asks for them by name, and one that is missing is a font that
    /// silently looks different.
    #[test]
    fn an_option_is_spelled_as_the_drawing_modules_do() {
        for (saved, spelled) in [(json!(" Varsity "), "varsity"), (json!(["varsity"]), "varsity"), (json!([]), ""), (json!(null), "")] {
            assert_eq!(word(Some(&saved)), spelled, "{saved}");
        }
    }

    #[test]
    fn every_file_of_the_page_is_packed() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/page-assets");
        let mut folders = vec![root.clone()];
        let mut files = Vec::new();
        while let Some(folder) = folders.pop() {
            for path in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() { folders.push(path) } else { files.push(path) }
            }
        }
        let name = |file: &std::path::PathBuf| format!("/{}", file.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/"));
        // The maker loop (including the baked motion nets) uses a separate page. No page reads the
        // settings of picture models.
        let is_ours = |name: &String| !name.ends_with(".md") && !name.ends_with(".txt") && !name.starts_with("/makers/") && !name.starts_with("/humanoid/") && !name.starts_with("/face/") && name != "/image-settings.json";
        let mut names: Vec<_> = files.iter().map(name).filter(is_ours).collect();
        names.sort();
        let mut packed: Vec<_> = PAGE.assets.iter().map(|(name, _)| *name).collect();
        packed.sort();
        assert_eq!(packed, names);
    }

    #[test]
    fn words_in_the_middle_or_without_a_place_are_the_same_picture_to_the_byte() {
        if chromium::missing().is_some() { return; }
        let drawn = |fields: Value| {
            let graph = json!({ "nodes": [{ "id": "a", "type": "lettering", "fields": fields }], "links": [] });
            let result = crate::Workflow::from_json(&graph.to_string()).unwrap().run(crate::RunOptions::new()).unwrap();
            result.nodes["a"].out["image"].clone()
        };
        let plain = drawn(json!({ "text": "I" }));
        for (fields, is_same) in [
            (json!({ "text": "I", "x": "", "y": null }), true), (json!({ "text": "I", "x": 50, "y": "50" }), true), (json!({ "text": "I", "x": 50, "y": 51 }), false),
        ] {
            assert!((drawn(fields.clone()) == plain) == is_same, "{fields}");
        }
    }

    /// What is checked before a browser runs, against the website's modules.
    #[test]
    fn recipes_are_read_as_the_packaged_texture_maker_reads_them() {
        if chromium::missing().is_some() { return; }
        let own = "A".repeat(43);
        let second = json!({"v": 2, "a": 50, "b": own, "pattern": 0.2, "surface": 1, "wear": 3, "seed": 0, "size": 512});
        let values = json!([
            null, true, "", "1", [1], {}, -2, -1, -0.0, 0, 0.5, 1, 1.0, 2, 3, 3.5, 50, 50.0, 256, 512, 1023, 1024, 4294967295_u32, 4294967296_u64,
            own, own.repeat(2), own.repeat(3), format!("{own}\n"), format!("{}B", "A".repeat(42)), format!("{}A", "*".repeat(42)), "é".repeat(43),
        ]);
        let mut recipes = vec![json!(null), json!(0), json!("x"), json!([])];
        for base in [recipe(), second] {
            for key in base.as_object().unwrap().keys().map(String::as_str).chain(["other"]) {
                recipes.extend(values.as_array().unwrap().iter().map(|value| {
                    let mut recipe = base.clone();
                    recipe[key] = value.clone();
                    recipe
                }));
                let mut without = base.clone();
                without.as_object_mut().unwrap().remove(key);
                recipes.push(without);
            }
        }
        let read = with_chromium("test", |session| {
            let folder = TempDir::new()?;
            session.open(&folder, &PAGE, Vec::new(), None)?.evaluate_promise(&format!(
                "fetch('./texture/recipe.mjs').then(file => file.text()).then(code => {{
                    const [source] = /function textureRecipe[\\s\\S]*?\\n}}\\n/.exec(code);
                    return {}.map(new Function(source + '; return textureRecipe')()).map(recipe => JSON.stringify(recipe));
                }})", Value::from(recipes.clone())
            ))
        }).unwrap();
        let read = read.as_array().unwrap();
        assert_eq!(read.len(), recipes.len());
        for (recipe, expected) in recipes.iter().zip(read) {
            assert_eq!(compact_json(&texture_recipe(recipe).into()), expected.as_str().unwrap(), "{recipe}");
        }
        let good = read.iter().filter(|recipe| **recipe != "null").count();
        assert!(good > 50 && good < read.len() / 2, "{good} of {} recipes are good", read.len());
    }

    /// No browser is needed for the checks before a run. Compare them
    /// here with the motion cards that will actually draw the film.
    #[test]
    fn motion_settings_are_read_as_the_cards_read_them() {
        if chromium::missing().is_some() { return; }
        let mut given = crate::requirements::Given {
            sources: &[], ports: &[("image", true)], lists: &[], media: &[], link: &|_| None,
            meshes: &|_| Vec::new(), picture: &crate::known_picture::KnownPicture::default,
            pending: &[],
            catalog: None,
            taken: &|_| false,
            spoken: None,
        };
        let values = json!([
            null, false, true, "", " ", [], [1], {}, -1, 0, 1, 1.5, 4, 5, 30, 31, 9999, 10000, "0x3", "2.0", "2x",
            "9:16", "sea", "#1234ab", ["#1234ab"], "none", "plan", "dense", "Spiral galaxy", " rain ", "toString", "orbit",
            {"effect":"rain"}, {"cell":[1, 1], "clips":{"fly":{"frames":1,"row":0,"seconds":1}}}
        ]);
        let mut cases = Vec::new();
        for ty in ["particles", "animate2d", "particlemorph", "inktransition"] {
            let fields: &[&str] = if matches!(ty, "particlemorph" | "inktransition") {
                &["aspect", "duration", "backdrop", "color", "seed", "plan", "mode", "word", "fit", "direction", "detail", "scatter", "playback", "hold"]
            } else {
                &["aspect", "duration", "backdrop", "color", "effect", "density", "seed", "cycles", "path", "size", "travel", "plan", "clip", "layout"]
            };
            for &field in fields {
                for value in values.as_array().unwrap() {
                    let mut case = json!({ "id": "n", "type": ty, "fields": { (field): value } });
                    if matches!(ty, "particlemorph" | "inktransition") {
                        case["type"] = "transitionimage".into();
                        case["fields"]["effect"] = ty.into();
                    }
                    cases.push(case);
                }
            }
        }
        for value in values.as_array().unwrap().iter().chain(&[json!("original"), json!("auto")]) {
            cases.push(json!({"id":"n", "type":"particlemorph", "end":true, "fields":{"fit":value}}));
            cases.push(json!({"id":"n", "type":"transitionimage", "end":true, "fields":{"effect":"particlemorph", "morphFit":value}}));
        }
        for fields in [
            json!({"path":"bad", "size":"", "travel":"0", "plan":" OrBiT "}),
            json!({"path":"still", "size":0, "travel":46, "plan":{"size":40}}),
            json!({"path":"custom", "size":"bad", "plan":{"points":[[0,0,0],[20,80,50]], "size":65}}),
        ] {
            cases.push(json!({"id":"n", "type":"animate2d", "fields":fields}));
        }
        for fields in [
            json!({"word": "🌸".repeat(64)}), json!({"word": "🌸".repeat(65)}), json!({"word": " A\nB "}),
            json!({"word": " ".repeat(256)}), json!({"word": " ".repeat(257)}), json!({"mode":"gather", "word": false}),
            json!({"plan": {"scatter": 0, "playback": "once"}, "scatter": "bad", "backdrop": "night"}),
        ] {
            cases.push(json!({"id":"n", "type":"transitionimage", "fields":fields}));
        }
        for effect in values.as_array().unwrap() {
            cases.push(json!({"id":"n", "type":"transitionimage", "fields":{"effect":effect}}));
        }
        cases.push(json!({"id":"n", "type":"transitionimage", "fields":{"effect":"inktransition", "plan":{"direction":"center"}, "direction":"bad", "fit":"contain"}}));
        let read = with_chromium("test", |session| {
            let folder = TempDir::new()?;
            session.open(&folder, &PAGE, Vec::new(), None)?.evaluate_promise(&format!(
                "import('./motion/card.mjs').then(({{ blocked }}) => {{
                    const loadMedia = async () => ({{ media: {{ animationReady() {{}} }} }});
                    return Promise.all({}.map(async n => {{
                        const ports = n.end ? ['image', 'image2'] : ['image'];
                        const links = ports.map(port => ({{from: {{node:'u', port:'image'}}, to: {{node:'n', port}}}}));
                        const nodes = [{{id:'u', type:'upload'}}, n];
                        return (await blocked({{nodes, links}}, new Set(['n']), {{loadMedia}}))?.message ?? null;
                    }}));
                }})", Value::from(cases.clone())
            ))
        }).unwrap();
        let read = read.as_array().unwrap();
        assert_eq!(read.len(), cases.len());
        for (case, expected) in cases.iter().zip(read) {
            // Exercise the same legacy step and fit migration as a saved graph.
            let graph = crate::graph::from_value(json!({"nodes":[case]})).unwrap();
            let node = &graph.nodes[0];
            given.ports = if case["end"] == true { &[("image", true), ("image2", true)] } else { &[("image", true)] };
            let text = crate::motion::check(node, &given).err().map(|error| error.message);
            assert_eq!(text.as_deref(), expected.as_str(), "{case}");
        }
    }

    #[test]
    fn qr_codes_are_those_of_the_packaged_module() {
        if chromium::missing().is_some() { return; }
        let half = crate::json_text::stand_in(0xD800).to_string();
        let parts = [
            "a", "Z", "9", "-", ".", ".com", ".Io", ".museum", "www.", "/", "?", "#", ":", ":80", " ", "\n", "\u{feff}", "é", "end.Then", "@", "https://",
            "HTTP://", &half, "\u{212a}", "ſ",
        ];
        let mut seed = 3_u64;
        let mut next = |most: usize| {
            seed = seed * 16807 % 2_147_483_647;
            seed as usize % most
        };
        let mut texts: Vec<String> = (0..20_000).map(|_| (0..1 + next(6)).map(|_| parts[next(parts.len())]).collect()).collect();
        // Every size that a code can have, and what is too long.
        texts.extend((0..670).step_by(7).chain([665, 666, 667]).map(|length| "nanoodle é ".chars().cycle().take(length).collect()));
        let answers = with_chromium("test", |session| {
            let folder = TempDir::new()?;
            session.open(&folder, &PAGE, Vec::new(), None)?.evaluate_promise(&format!(
                "import('./qr/qr.mjs').then(({{ contents, qr, squaresFor }}) => {}.map((text, at) => {{
                    try {{
                        const holds = contents(text);
                        return [holds.toWellFormed(), at % 100 && at < 20000 ? '' : squaresFor(qr(holds)).join('')];
                    }} catch (error) {{ return [error.message]; }}
                }}))", compact_json(&texts.clone().into())
            ))
        }).unwrap();
        let (mut links, mut codes) = (0, 0);
        for (text, answer) in texts.iter().zip(answers.as_array().unwrap()) {
            let holds = match contents(text) {
                Ok(holds) => holds,
                Err(error) => {
                    assert_eq!(answer, &json!([error.message]), "{text:?}");
                    continue;
                }
            };
            assert_eq!(answer[0], holds, "{text:?}");
            links += usize::from(holds.len() > text.len());
            if answer[1] != "" {
                let dark: String = squares(&holds).1.iter().map(|dark| if *dark { '1' } else { '0' }).collect();
                assert!(answer[1] == dark, "{text:?}");
                codes += 1;
            }
        }
        assert!(links > 50 && codes > 200, "{links} bare links, {codes} codes");
    }

    #[test]
    fn the_seed_of_a_qr_code_changes_its_drawing_and_1_is_the_usual_one() {
        if chromium::missing().is_some() { return; }
        let code = |id: &str, seed: Value| json!({ "id": id, "type": "qr", "fields": { "text": "nanoodle.com", "seed": seed } });
        let usual = json!({ "id": "a", "type": "qr", "fields": { "text": "nanoodle.com" } });
        let graph = json!({ "nodes": [usual, code("b", json!(1)), code("c", json!(2))], "links": [] });
        let result = crate::Workflow::from_json(&graph.to_string()).unwrap().run(crate::RunOptions::new()).unwrap();
        let picture = |id: &str| result.nodes[id].out["image"].as_str().unwrap().to_owned();
        assert!(picture("a") == picture("b"), "1 is the usual one");
        assert!(picture("a") != picture("c"), "2 is another one");
    }

    #[test]
    fn chromium_reaches_no_address_but_127_0_0_1() {
        if chromium::missing().is_some() { return; }
        let reached = |host: &str| {
            with_chromium("lettering", |session| {
                let folder = TempDir::new()?;
                session.open(&folder, &PAGE, Vec::new(), None)?.evaluate_promise(&format!(
                    "fetch('http://{host}:' + location.port + '/page.html', {{ mode: 'no-cors' }}).then(() => true, () => false)"))
            }).unwrap()
        };
        assert_eq!(reached("127.0.0.1"), json!(true));
        assert_eq!(reached("localhost"), json!(false));
    }

    #[test]
    fn when_the_step_that_draws_a_shared_recipe_is_stopped_a_waiting_step_draws_it() {
        if chromium::missing().is_some() { return; }
        let drawings = Drawings::default();
        let first = CancelToken::new();
        std::thread::scope(|scope| {
            let stopped = scope.spawn(|| {
                let _current = stop::enter(Stop::new(first.clone(), None));
                drawings.picture(recipe())
            });
            while !drawings.0.is_at_work() {
                std::thread::yield_now();
            }
            let waiting = scope.spawn(|| drawings.picture(recipe()));
            first.cancel();
            assert_eq!(stopped.join().unwrap().unwrap_err().code, Some(ErrorCode::Cancelled));
            assert!(waiting.join().unwrap().unwrap().starts_with("data:image/jpeg;base64,"));
        });
    }
}
