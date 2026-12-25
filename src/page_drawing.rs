//! What the website's own drawing modules make for a step: the words of a
//! Lettering step cut from cloth, and the picture of a Texture maker recipe.
//! `page-assets/page.html` runs them in Chromium.

use crate::chromium::{assets, with_chromium, File, Session, Site};
use crate::inputs::Inputs;
use crate::lettering::{NO_WORDS, TOO_MANY_LETTERS};
use crate::local_media::TempDir;
use crate::media::{sniff_mime, url_bytes_within};
use crate::nodes::NodeOutcome;
use crate::unset::js_trim;
use crate::values::{compact_json, object, value_text};
use crate::{stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

static PAGE: Site = Site {
    assets: assets!("page-assets":
        "page.html", "lettering/lettering.mjs", "texture/texture.mjs", "texture/recipe.mjs", "texture/texture-net.json",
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

fn draw(session: &Session, job: &str, input: Value, files: Vec<File>) -> Result<String> {
    let folder = TempDir::new()?;
    let mut page = session.open(&folder, &PAGE, files)?;
    let answer = page.evaluate_promise(&format!("window.__nanoodle.run({}, {})", Value::from(job), compact_json(&input)))?;
    match answer["value"].as_str() {
        Some(picture) => Ok(picture.to_owned()),
        None => {
            let why = answer["error"].as_str().unwrap_or("the page made no picture");
            let code = match why {
                NO_WORDS => ErrorCode::MissingInput,
                TOO_MANY_LETTERS => ErrorCode::InvalidInput,
                _ => ErrorCode::MediaFailed,
            };
            Err(NanoodleError::with_code(code, why))
        }
    }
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
        for port in ["material", "background"] {
            let Some(url) = inputs.text(port) else { continue };
            let bytes = url_bytes_within(url, &format!("the {port} picture"), session.time_left())?;
            input.insert(port.into(), format!("/{port}").into());
            // Chromium looks at the bytes of every picture but an SVG.
            files.push((format!("/{port}"), sniff_mime(&bytes), bytes));
        }
        draw(session, "lettering", input.into(), files)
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
        let drawn = with_chromium("texture recipe", |session| draw(session, "texture", recipe, Vec::new()));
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
    use serde_json::json;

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
        let mut names: Vec<_> = files.iter().map(name).filter(|name| !name.ends_with(".md") && !name.ends_with(".txt")).collect();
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
            session.open(&folder, &PAGE, Vec::new())?.evaluate_promise(&format!(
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
                session.open(&folder, &PAGE, Vec::new())?.evaluate_promise(&format!(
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
