//! What `page-assets/page.html` makes in Chromium. With the website's own
//! drawing modules: the words of a Lettering step cut from cloth, and the
//! picture of a Texture maker recipe. By itself: an SVG as pixels. The films of
//! Video lettering are in [`crate::local_media::vlettering`].

use crate::chromium::{assets, with_chromium, Answer, File, Page, Session, Site};
use crate::inputs::Inputs;
use crate::lettering::{NO_WORDS, TOO_MANY_LETTERS};
use crate::local_media::TempDir;
use crate::media::{bytes_to_data_url, sniff_mime, url_bytes_within};
use crate::nodes::NodeOutcome;
use crate::unset::js_trim;
use crate::values::{compact_json, object, value_text};
use crate::{stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

static PAGE: Site = Site {
    assets: assets!("page-assets":
        "page.html", "vlettering.mjs", "lettering/lettering.mjs", "lettering/card.mjs", "lettering/film.mjs",
        "texture/texture.mjs", "texture/recipe.mjs", "texture/texture-net.json",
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
        match self.run(job, input)? {
            Value::String(picture) => Ok(picture),
            _ => Err(NanoodleError::with_code(ErrorCode::MediaFailed, "the page made no picture")),
        }
    }
}

/// An SVG as a `data:` URL of type `mime`: a PNG, or a JPEG on black. `plan`
/// gets the size a browser gives the SVG. It answers with the size of the
/// picture, and where on it the SVG goes: left, top, width and height.
pub(crate) fn draw_svg(bytes: &[u8], mime: &str, plan: impl FnOnce((u32, u32)) -> Result<((u32, u32), [f64; 4])>) -> Result<String> {
    with_chromium("SVG drawing", |session| {
        let svg = bytes_to_data_url(bytes, Some("image/svg+xml"));
        let mut drawer = Drawer::open(session, Vec::new(), None)?;
        let own = drawer.run("svgSize", json!({ "svg": svg }))?;
        let side = |at: usize| own[at].as_u64().and_then(|side| u32::try_from(side).ok()).unwrap_or(u32::MAX);
        let ((width, height), place) = plan((side(0), side(1)))?;
        drawer.draw("svgPicture", json!({ "svg": svg, "type": mime, "canvas": [width, height], "place": place }))
    })
}

/// Put the pictures on these ports among the `files` of the page, and where
/// they are into its `input`.
pub(crate) fn pictures_for(session: &Session, inputs: &Inputs, ports: &[&str], files: &mut Vec<File>, input: &mut Map<String, Value>) -> Result<()> {
    for port in ports {
        let Some(url) = inputs.text(port) else { continue };
        let bytes = url_bytes_within(url, &format!("the {port} picture"), session.time_left())?;
        // Chromium looks at the bytes of every picture but an SVG. From an
        // address, an SVG with HTML inside makes the drawing unreadable.
        let at = match sniff_mime(&bytes) {
            svg @ "image/svg+xml" => bytes_to_data_url(&bytes, Some(svg)),
            mime => {
                files.push((format!("/{port}"), mime, bytes));
                format!("/{port}")
            }
        };
        input.insert((*port).into(), at.into());
    }
    Ok(())
}

/// The words, cut from the picture on `material` and sewn on the one on
/// `background`, or on and from cloth of the step's colors.
pub(crate) fn run_lettering(node: &Node, inputs: &Inputs) -> Result<NodeOutcome> {
    let mut input = Map::new();
    for field in ["text", "font", "finish", "color", "backgroundColor"] {
        let Some(value) = node.fields.get(field) else { continue };
        let value = if matches!(field, "font" | "finish") { js_trim(&value_text(value)).to_lowercase().into() } else { value.clone() };
        input.insert(field.into(), value);
    }
    let picture = with_chromium("lettering", |session| {
        let mut files = Vec::new();
        pictures_for(session, inputs, &["material", "background"], &mut files, &mut input)?;
        Drawer::open(session, files, None)?.draw("lettering", input)
    })?;
    Ok(NodeOutcome::Done(object("image", picture)))
}

/// The pictures of recipes, so that the steps of a run draw equal ones once.
/// The lock of a picture is held while it is drawn. A step that is stopped
/// leaves nothing, and the next in line draws it.
#[derive(Default)]
pub(crate) struct Drawings(Mutex<HashMap<String, Drawing>>);

type Drawing = Arc<Mutex<Option<Result<String>>>>;

impl Drawings {
    /// The picture of a plain recipe.
    pub fn picture(&self, recipe: Value) -> Result<String> {
        let drawing = self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(compact_json(&recipe)).or_default().clone();
        let mut picture = stop::current().lock(&drawing)?;
        if let Some(done) = &*picture {
            return done.clone();
        }
        let drawn = with_chromium("texture recipe", |session| Drawer::open(session, Vec::new(), None)?.draw("texture", recipe));
        if stop::current().check().is_ok() {
            *picture = Some(drawn.clone());
        }
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chromium;
    use crate::stop::{CancelToken, Stop};
    use crate::texture_recipe::texture_recipe;

    fn recipe() -> Value {
        json!({"v": 1, "a": 50, "b": -1, "mix": 0, "seed": 1, "size": 256})
    }

    /// The page asks for them by name, and one that is missing is a font that
    /// silently looks different.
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
        // The loop page of `makers` is packed there, and QR codes are not in
        // this executor yet.
        let elsewhere = |name: &str| ["/makers/", "/qr/"].iter().any(|folder| name.starts_with(folder));
        let mut names: Vec<_> = files.iter().map(name).filter(|name| !name.ends_with(".md") && !name.ends_with(".txt") && !elsewhere(name)).collect();
        names.sort();
        let mut packed: Vec<_> = PAGE.assets.iter().map(|(name, _)| *name).collect();
        packed.sort();
        assert_eq!(packed, names);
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
        let is_drawing = || drawings.0.lock().unwrap().values().any(|drawing| drawing.try_lock().is_err());
        std::thread::scope(|scope| {
            let stopped = scope.spawn(|| {
                let _current = stop::enter(Stop::new(first.clone(), None));
                drawings.picture(recipe())
            });
            while !is_drawing() {
                std::thread::yield_now();
            }
            let waiting = scope.spawn(|| drawings.picture(recipe()));
            first.cancel();
            assert_eq!(stopped.join().unwrap().unwrap_err().code, Some(ErrorCode::Cancelled));
            assert!(waiting.join().unwrap().unwrap().starts_with("data:image/jpeg;base64,"));
        });
    }
}
