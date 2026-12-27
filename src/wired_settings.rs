//! A text that a wire brings to a setting becomes a value that the editor's
//! control for it could hold: "about 8 seconds" is the length 8, "portrait"
//! the upright size of the list.
//!
//! The texts come from models. So everything here takes time in proportion to
//! the length of the text, also when it was made to be slow.

use crate::media::holds_file;
use crate::model_settings::{clamp, round};
use crate::setting_kit::{Choice, Control, SettingKit};
use crate::setting_ports::{option_key, takes_options};
use crate::source_shape::{digits, several_shapes, sides_of, Shape};
use crate::unset::{js_number, js_trim};
use crate::values::{json_number, number_text, one_line, yes_no_word};
use crate::video::model_opts;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};

fn refusal(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, message)
}

pub(crate) fn unread() -> NanoodleError {
    refusal("This model’s settings are not known, so the value from the wire can’t be used. Check your connection or pick another model.")
}

// ---- what a text says ----

/// The text after one space, if it starts with one. White space in the texts
/// here is a single space.
fn after_space(text: &str) -> &str {
    text.strip_prefix(' ').unwrap_or(text)
}

fn after_letters(text: &str) -> &str {
    text.trim_start_matches(|c: char| c.is_ascii_lowercase())
}

fn maybe<'t>(text: &'t str, start: &str) -> &'t str {
    text.strip_prefix(start).unwrap_or(text)
}

/// "1:30", "2 min" or "1m 20s" and nothing else, in seconds.
fn clock(text: &str) -> Option<f64> {
    let text = after_space(text);
    let length = digits(text);
    let minutes: f64 = text[..length].parse().ok().filter(|_| length <= 2)?;
    let rest = &text[length..];
    let (seconds, rest) = if let Some(rest) = rest.strip_prefix(':') {
        let seconds = rest.get(..2).filter(|two| digits(two) == 2 && *two < "60")?;
        (seconds, &rest[2..])
    } else {
        let rest = after_space(rest).strip_prefix('m')?;
        let rest = rest.strip_prefix("in").map_or(rest, after_letters);
        let rest = after_space(maybe(rest, "."));
        let (seconds, rest) = rest.split_at(digits(rest));
        let rest = maybe(after_space(rest), "s");
        (seconds, maybe(rest.strip_prefix("ec").map_or(rest, after_letters), "."))
    };
    (!seconds.is_empty() && after_space(rest).is_empty()).then(|| minutes * 60.0 + js_number(seconds))
}

/// How long a number at the start of the text is: digits, then groups of
/// them after a point or a comma.
fn number_length(text: &str, marks: &[char]) -> usize {
    let mut end = digits(text);
    while let Some(group) = text[end..].strip_prefix(marks).map(digits).filter(|group| *group > 0) {
        end += 1 + group;
    }
    end
}

/// The one number in a text: "8", "8 seconds", "about 8s", ".5". With `time`,
/// minutes count too ("1:30", "2 min"). None when there is none, more than
/// one, or one of something else: "3 shots" is no length. "30%" counts only
/// with `percent`.
pub(crate) fn number_in(text: &str, time: bool, percent: bool) -> Option<f64> {
    let text = text.to_lowercase();
    if let Some(seconds) = Some(&text).filter(|_| time).and_then(|text| clock(text)) {
        return Some(seconds);
    }
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let (found, rest) = text[start..].split_at(number_length(&text[start..], &['.', ',']));
    if rest.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut groups = found.split(',');
    let is_grouped = found.contains(',') && groups.next().is_some_and(|first| (1..=3).contains(&digits(first)) && digits(first) == first.len())
        && groups.all(|group| group.len() == 3 && digits(group) == 3);
    // What stands right before the digits: their point or comma, and a sign.
    let is_word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
    let before = &text[..start];
    let pointed = before.strip_suffix(['.', ',']).filter(|before| !before.ends_with(|c| is_word(c) || c == ','));
    let size = js_number(&match pointed {
        Some(_) => format!(".{found}"),
        None if is_grouped => found.replace(',', ""),
        None => found.replacen(',', ".", 1),
    });
    let is_negative = pointed.unwrap_or(before).strip_suffix(['-', '−', '–']).is_some_and(|before| !before.ends_with(is_word));
    let rest = after_space(rest);
    if !size.is_finite() || rest.starts_with('%') && !percent {
        return None;
    }
    let size = if is_negative { -size } else { size };
    let unit = maybe(rest, "-");
    let is_letter = |c: char| matches!(c, 'a'..='z' | 'à'..='ÿ' | '秒' | '分');
    let unit = &unit[..unit.find(|c| !is_letter(c)).unwrap_or(unit.len())];
    match unit {
        _ if !time => Some(size),
        "" | "s" => Some(size),
        "m" => Some(size * 60.0),
        "ms" => Some(size / 1000.0),
        unit if ["sec", "sek", "seg", "秒"].iter().any(|second| unit.starts_with(second)) => Some(size),
        unit if unit.starts_with("min") || unit.starts_with('分') => Some(size * 60.0),
        unit if unit.starts_with("milli") => Some(size / 1000.0),
        _ => None,
    }
}

/// The shape that a text names.
struct Wanted {
    ratio: f64,
    /// None without a size.
    pixels: Option<f64>,
    /// It is a word such as "landscape".
    is_word: bool,
}

/// The sides of "9:16" or "1080 x 1920" at the start of the text, the sign
/// between them, and where they end.
fn sides_at(text: &str) -> Option<(f64, char, f64, usize)> {
    fn side(text: &str) -> usize {
        let whole = digits(text);
        whole + text[whole..].strip_prefix('.').map(digits).filter(|part| whole > 0 && *part > 0).map_or(0, |part| 1 + part)
    }
    let first = side(text);
    let rest = after_space(&text[first..]);
    let sign = rest.chars().next().filter(|sign| matches!(sign, ':' | '/' | 'x' | '×' | '*'))?;
    let rest = after_space(&rest[sign.len_utf8()..]);
    let second = side(rest);
    let start = text.len() - rest.len();
    (second > 0).then(|| (js_number(&text[..first]), sign, js_number(&rest[..second]), start + second))
}

/// The shape of "9:16", "1080 x 1920" or "portrait mode". None when the text
/// names none, or more than one.
fn shape_in(text: &str) -> Option<Wanted> {
    let text = text.to_lowercase();
    let (mut found, mut at) = (None, 0);
    while let Some(start) = text[at..].find(|c: char| c.is_ascii_digit()).map(|start| at + start) {
        match sides_at(&text[start..]) {
            Some(_) if found.is_some() => return None,
            Some((width, sign, height, length)) => {
                found = Some((width, sign, height));
                at = start + length;
            }
            None => at = start + digits(&text[start..]),
        }
    }
    if let Some((width, sign, height)) = found {
        let pixels = Some(width * height).filter(|_| matches!(sign, 'x' | '×' | '*') && width >= 64.0 && height >= 64.0);
        return Some(Wanted { ratio: width / height, pixels, is_word: false }).filter(|shape| (0.25..=4.0).contains(&shape.ratio));
    }
    let (mut count, mut named) = (0, None);
    for word in text.split(|c: char| !c.is_ascii_lowercase()).filter(|word| !word.is_empty()) {
        count += 1;
        let ratio = match word {
            "landscape" | "horizontal" | "wide" | "widescreen" => 16.0 / 9.0,
            "portrait" | "vertical" | "tall" => 9.0 / 16.0,
            "square" => 1.0,
            _ => continue,
        };
        if named.replace(ratio).is_some_and(|other| other != ratio) {
            return None;
        }
    }
    named.filter(|_| count < 4).map(|ratio| Wanted { ratio, pixels: None, is_word: true })
}

// ---- the choice that it means ----

/// The shape of a choice: "9:16", "1024x1536", "portrait_16_9", "720p_9:16"
/// (tier 720p).
#[derive(Clone)]
struct ChoiceShape {
    ratio: f64,
    pixels: Option<f64>,
    tier: String,
    /// It says how many pixels it has.
    is_exact: bool,
}

/// None for 1k and 2k, which are sizes and not shapes.
fn choice_shape(value: &str) -> Option<ChoiceShape> {
    let value = js_trim(value).to_lowercase();
    let tier = digits(&value);
    let (tier, rest) = value.split_at(if tier > 0 && value[tier..].starts_with('p') { tier + 1 } else { 0 });
    let rest = maybe(rest, "_");
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if rest.strip_suffix('k').is_some_and(is_number) || rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let (ratio, pixels) = match rest.split_once(':').filter(|(width, height)| is_number(width) && is_number(height)) {
        Some((width, height)) => (js_number(width) / js_number(height), None),
        None => Shape::of(rest).map(|shape| (shape.ratio, shape.pixels))?,
    };
    let is_exact = sides_of(rest).is_some_and(|(_, bare)| !bare);
    (ratio > 0.0 && ratio.is_finite()).then(|| ChoiceShape { ratio, pixels, tier: tier.to_owned(), is_exact })
}

fn lists_shapes(options: Option<&[Choice]>) -> bool {
    several_shapes(options.into_iter().flatten().filter_map(|(value, _)| choice_shape(value)).map(|shape| shape.ratio))
}

/// The first of those with the least measure.
fn least<T>(items: impl IntoIterator<Item = T>, measure: impl Fn(&T) -> (f64, f64)) -> Option<T> {
    items.into_iter().map(|item| (measure(&item), item)).reduce(|best, next| if next.0 < best.0 { next } else { best }).map(|(_, item)| item)
}

/// The choice nearest to a shape, always on its own side: a portrait never
/// becomes a landscape or a square. Of those with that shape, the largest that
/// is no bigger than the size asked for, else than the saved one. A word such
/// as "landscape" never makes the picture bigger than the saved one while a
/// smaller landscape is listed: bigger often costs more. That goes by listed
/// pixels only, because how big "portrait_4_3" is differs from model to model.
fn shaped_choice(options: &[Choice], want: &Wanted, saved: &str) -> Option<String> {
    const ROOM: f64 = 1.05;
    let side = |ratio: f64| if (ratio - 1.0).abs() < 0.02 { 0.0 } else { (ratio - 1.0).signum() };
    let was = choice_shape(saved);
    let was_pixels = was.as_ref().and_then(|was| was.pixels);
    let mut fit: Vec<(&str, ChoiceShape)> = options.iter().filter_map(|(value, _)| Some((value.as_str(), choice_shape(value)?)))
        .filter(|(_, shape)| side(shape.ratio) == side(want.ratio)).collect();
    // The same resolution, so the price stays.
    let tier = was.as_ref().map_or("", |was| was.tier.as_str());
    if fit.iter().any(|(_, shape)| shape.tier == tier) {
        fit.retain(|(_, shape)| shape.tier == tier);
    }
    if want.is_word && fit.iter().all(|(_, shape)| shape.is_exact) {
        let pixels = |shape: &ChoiceShape| shape.pixels.unwrap_or(f64::INFINITY);
        let smallest = fit.iter().map(|(_, shape)| pixels(shape)).fold(f64::INFINITY, f64::min);
        let most = was_pixels.unwrap_or(1024.0 * 1024.0).max(smallest) * ROOM;
        fit.retain(|(_, shape)| pixels(shape) <= most);
    }
    let off = |shape: &ChoiceShape| (shape.ratio / want.ratio).ln().abs();
    let best = fit.iter().map(|(_, shape)| off(shape)).fold(f64::INFINITY, f64::min);
    let grown = |shape: &ChoiceShape| match want.pixels.or(was_pixels).zip(shape.pixels) {
        None => 0.0,
        Some((pixels, own)) if own <= pixels * ROOM => pixels / own,
        Some((pixels, own)) => 100.0 * own / pixels,
    };
    let near = fit.into_iter().filter(|(_, shape)| off(shape) <= best + 0.03);
    least(near, |(_, shape)| (grown(shape), off(shape))).map(|(value, _)| value.to_owned())
}

/// The step nearest to a number of pixels, a tie to the smaller: "1k", "1.5K",
/// "4mp", or "1080p", which is a wide frame.
fn size_step(options: &[Choice], pixels: f64) -> Option<String> {
    let step = |value: &str| {
        let unit = value.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let (number, unit) = (js_number(&value[..unit]), value[unit..].to_ascii_lowercase());
        Some((number, unit)).filter(|(number, unit)| *number > 0.0 && matches!(unit.as_str(), "k" | "p" | "mp"))
    };
    let is_frame = |value: &str| value.strip_suffix(['p', 'P']).is_some_and(|lines| !lines.is_empty() && digits(lines) == lines.len());
    let wide = if options.iter().any(|(value, _)| is_frame(value)) { 9.0 / 16.0 } else { 1.0 };
    let steps = options.iter().filter_map(|(value, _)| step(value).map(|(number, unit)| {
        let own = match unit.as_str() {
            "p" => number * number * 16.0 / 9.0,
            "k" => (number * 1024.0).powi(2) * wide,
            _ => number * f64::from(1 << 20),
        };
        (value, number, own)
    }));
    least(steps, |(_, number, own)| ((pixels / own).ln().abs(), *number)).map(|(value, ..)| value.clone())
}

/// The choice that a text names word for word, in any case.
fn named_choice(text: &str, options: &[Choice]) -> Option<String> {
    fn flat(text: &str) -> String {
        let text: Vec<char> = text.to_lowercase().chars().map(|c| if matches!(c, '×' | '*') { 'x' } else { c }).collect();
        let is_kept = |at: usize| match text[at] {
            '-' => text.get(at + 1).is_some_and(char::is_ascii_digit),
            c => c != '_' && !crate::unset::js_space(c),
        };
        (0..text.len()).filter(|&at| is_kept(at)).map(|at| text[at]).collect()
    }
    let wanted = flat(text);
    let find = |fits: &dyn Fn(&Choice) -> bool| options.iter().find(|option| fits(option));
    find(&|(value, _)| value == text).or_else(|| find(&|(value, _)| flat(value) == wanted)).or_else(|| find(&|(_, label)| flat(label) == wanted))
        .map(|(value, _)| value.clone())
}

/// The number of a choice such as "8", "8 sec" or "24fps".
fn choice_number(value: &str) -> Option<f64> {
    let sign = usize::from(value.starts_with('-'));
    let whole = digits(&value[sign..]);
    let part = value[sign + whole..].strip_prefix('.').map(digits).filter(|part| whole > 0 && *part > 0).map_or(0, |part| 1 + part);
    let (number, unit) = value.split_at(sign + whole + part);
    let unit = unit.trim_start_matches(crate::unset::js_space).to_ascii_lowercase();
    (whole > 0 && matches!(unit.as_str(), "" | "s" | "sec" | "x" | "fps")).then(|| js_number(number))
}

/// The choice that a text means. A number between two of them goes to the
/// nearest, a tie to the lower.
fn choice_for(text: &str, control: &Control) -> Option<String> {
    let options = control.options.as_deref().unwrap_or_default();
    if let Some(named) = named_choice(text, options) {
        return Some(named);
    }
    let numbers: Vec<(&str, f64)> = options.iter().filter_map(|(value, _)| Some((value.as_str(), choice_number(value)?))).collect();
    let is_open = |value: &str| ["auto", "source", "original", "default"].iter().any(|word| value.eq_ignore_ascii_case(word));
    if !numbers.is_empty() && options.iter().all(|(value, _)| choice_number(value).is_some() || is_open(value)) {
        let wanted = number_in(text, control.time, false)?;
        return least(numbers, |(_, number)| ((number - wanted).abs(), *number)).map(|(value, _)| value.to_owned());
    }
    let want = shape_in(text);
    let shaped = want.as_ref().filter(|_| lists_shapes(Some(options))).and_then(|want| shaped_choice(options, want, &control.saved));
    if shaped.is_some() {
        return shaped;
    }
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | ':'))).collect(); // "720", "in 720p"
    let mut said = options.iter().filter(|(value, _)| {
        let value = value.to_lowercase();
        value.contains(|c: char| c.is_ascii_digit()) && (words.contains(&value.as_str()) || words.contains(&value.strip_suffix('p').unwrap_or(&value)))
    });
    match (said.next(), said.next()) {
        (Some((value, _)), None) => Some(value.clone()),
        _ => size_step(options, want?.pixels?),
    }
}

// ---- the settings of a step ----

/// Refuse a wire into an option of the model that no wire can fill, or that no
/// model has.
pub(crate) fn check_option_wire(port: &str, kit: &SettingKit) -> Result<()> {
    match option_key(port).filter(|key| !kit.allows(key)) {
        Some(key) => Err(refusal(format!("A wire can’t set “{}” on this model. Remove that wire from the workflow.", kit.label(key)))),
        None => Ok(()),
    }
}

/// The texts that a wire can choose from at an option of the model. A number
/// has none, and nothing about the inputs depends on one.
pub(crate) fn option_choices(port: &str, kit: &SettingKit) -> Vec<String> {
    match option_key(port).and_then(|key| kit.option(key)) {
        Some(control) if control.is_switch => vec!["yes".into(), "no".into()],
        Some(control) => control.options.into_iter().flatten().map(|(value, _)| value).filter(|value| !value.is_empty()).collect(),
        None => Vec::new(),
    }
}

/// Refuse a wire from the yes or no of a step into a switch, before anything
/// is paid. It brings the text that was judged, and on the other answer the
/// step does not run at all.
pub(crate) fn check_switch_wire(port: &str, kit: &SettingKit, node: &Node) -> Result<()> {
    let control = match option_key(port) {
        Some(key) => kit.option(key).filter(|_| kit.suits_step(key)),
        None => kit.settings(node).into_iter().find(|control| control.port == port),
    };
    match control.filter(|control| control.is_switch) {
        Some(Control { label, .. }) => Err(refusal(format!(
            "A yes or no only decides whether a step runs, so it can’t turn “{label}” on or off. Connect it to “run only if” instead."
        ))),
        None => Ok(()),
    }
}

/// The start of a long text for a message, never with half an emoji at its
/// end.
pub(crate) fn short_text(text: &str) -> String {
    let mut room = 60;
    let start: String = text.chars().take_while(|c| {
        let fits = room >= c.len_utf16();
        room = if fits { room - c.len_utf16() } else { 0 };
        fits
    }).collect();
    if start.len() < text.len() { start + "…" } else { start }
}

/// What stops the step when the text of a wire fits nothing.
fn misfit(control: &Control, text: &str) -> NanoodleError {
    let got = short_text(text);
    let mut letters = control.label.chars();
    let label: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
    let says = |what: String| refusal(format!("{label} got “{got}” from its wire. Use {what}."));
    if control.is_switch {
        return says("yes or no".into());
    }
    let values: Vec<&str> = control.options.iter().flatten().map(|(value, _)| value.as_str()).filter(|value| !value.is_empty()).collect();
    let numbers: Vec<f64> = values.iter().map(|value| js_number(value)).collect();
    let is_row = values.len() > 8 && numbers.iter().all(|x| x.is_finite()) && numbers.windows(2).all(|pair| pair[1] - pair[0] == numbers[1] - numbers[0]);
    if !values.is_empty() && !is_row {
        let more = if values.len() > 24 { " …" } else { "" };
        return says(format!("one of these: {}{more}", values[..values.len().min(24)].join(", ")));
    }
    let ends = if is_row { numbers.first().copied().zip(numbers.last().copied()) } else { control.min.zip(control.max) };
    says(ends.map_or("one number".into(), |(from, to)| format!("one number from {} to {}", number_text(from), number_text(to))))
}

/// What people and models put around a word.
pub(crate) const MARKS: &str = "\"'*_`";

/// A text without the characters of `marks` around it, and without .,;! at
/// its end.
pub(crate) fn without<'t>(marks: &str, text: &'t str) -> &'t str {
    text.trim_start_matches(|c| marks.contains(c)).trim_end_matches(|c| marks.contains(c) || matches!(c, '.' | ',' | ';' | '!'))
}

/// Does the text ask for the shape of the picture? "auto", "same as input",
/// "match the source".
fn is_from_source(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let is_lead = |lead: &str| matches!(lead.strip_suffix([' ', '_']).unwrap_or(lead), "" | "match" | "same" | "same as" | "as");
    matches!(text.as_str(), "auto" | "match")
        || ["source", "input", "input image", "picture"].iter().filter_map(|noun| text.strip_suffix(noun))
            .any(|lead| is_lead(lead) || lead.strip_suffix("the ").is_some_and(is_lead))
}

fn is_size_or_aspect(port: &str) -> bool {
    matches!(port, "size" | "aspect")
}

/// Put the texts of a step's setting wires into its fields, which are fitted
/// to the model that runs. The first text that fits nothing is an error. A
/// blank one clears the setting, but leaves a switch as it is. One for a
/// setting that the model does not have is left out. Without a kit no text
/// can be read.
pub(crate) fn fill_wired_settings(node: &mut Node, texts: &[(String, String)], kit: Option<&SettingKit>) -> Result<()> {
    if texts.is_empty() {
        return Ok(());
    }
    let kit = kit.ok_or_else(unread)?;
    if takes_options(&node.ty) {
        node.fields.insert("modelOpts".into(), model_opts(node).into());
    }
    // The shape and size first, because other settings depend on them.
    // Options that need another choice come last.
    let rank = |port: &str| match option_key(port) {
        None if is_size_or_aspect(port) || port == "resolution" => 0,
        None => 1,
        Some(key) => if kit.is_conditional(key) { 3 } else { 2 },
    };
    let mut in_turn: Vec<&(String, String)> = texts.iter().collect();
    in_turn.sort_by_key(|(port, _)| rank(port));
    for (port, text) in in_turn {
        check_option_wire(port, kit)?;
        fill_one(node, texts, kit, port, text)?;
    }
    // An option that does not apply beside the others that are now set stays
    // out, as when they are picked by hand.
    loop {
        let idle: Vec<String> = model_opts(node).keys().filter(|key| !kit.applies(node, key)).cloned().collect();
        if idle.is_empty() {
            return Ok(());
        }
        let options = options_of(node);
        idle.iter().for_each(|key| drop(options.shift_remove(key)));
    }
}

fn options_of(node: &mut Node) -> &mut Map<String, Value> {
    let options = node.fields.entry("modelOpts").or_insert_with(|| Map::new().into());
    options.as_object_mut().expect("put there as an object")
}

fn fill_one(node: &mut Node, texts: &[(String, String)], kit: &SettingKit, port: &str, text: &str) -> Result<()> {
    let key = option_key(port);
    let raw = one_line(text);
    let text = js_trim(without(MARKS, &raw));
    let mut settings = if key.is_none() { kit.settings(node) } else { Vec::new() };
    let mut take = |fits: &dyn Fn(&Control) -> bool| settings.iter().position(fits).map(|at| settings.remove(at));
    let own = match key {
        None => take(&|control| control.port == port),
        Some(key) => {
            let saved = model_opts(node).get(key).map(crate::values::value_text).unwrap_or_default();
            let has_choice = |control: &Control| control.options.as_ref().is_none_or(|options| options.len() != 1);
            kit.option(key).filter(|control| has_choice(control) && kit.suits_step(key) && kit.applies(node, key)).map(|control| Control { saved, ..control })
        }
    };
    let from_source = is_from_source(text);
    let (mut control, mut step) = (own, None);
    // The shape goes by another name on some models: a wire names one, or the
    // model was changed after the wire was drawn. A size that lists steps such
    // as 1k and 2k keeps the step that a text names, or the one nearest to its
    // pixels.
    let options = control.as_ref().and_then(|own| own.options.as_deref());
    if is_size_or_aspect(port) && !lists_shapes(options)
        && options.is_none_or(|options| (from_source || shape_in(text).is_some()) && named_choice(text, options).is_none())
    {
        let is_wired = |port: &str| texts.iter().any(|(wired, _)| wired == port);
        let other = take(&|other| {
            (is_size_or_aspect(&other.port) || other.port == "resolution") && lists_shapes(other.options.as_deref()) && !is_wired(&other.port)
        });
        if let Some(other) = other.filter(|other| control.is_none() || !from_source || other.from_picture.is_some()) {
            step = control.as_ref().and_then(|own| choice_for(text, own));
            control = Some(other);
        }
    }
    let Some(control) = control.filter(|control| !control.locked) else { return Ok(()) };
    if holds_file(&raw) {
        return Err(misfit(&control, &raw)); // It is no text, but its base64 can hold a number or a shape by chance.
    }
    if let Some(choice) = control.from_picture.as_deref().filter(|_| from_source) {
        node.fields.insert("matchSource".into(), true.into());
        if !choice.is_empty() {
            node.fields.insert(control.port, choice.into());
        }
        return Ok(());
    }
    let value = match &control.options {
        _ if control.is_switch && text.is_empty() => return Ok(()),
        _ if control.is_switch => yes_no_word(text).map(|word| Value::from(word == "true")),
        _ if text.is_empty() => Some("".into()),
        Some(options) if options.iter().any(|(value, _)| *value == raw) => Some(Value::from(raw.as_str())),
        Some(_) => choice_for(text, &control).or_else(|| control.also.as_ref().is_some_and(|also| also(text)).then(|| text.to_owned())).map(Value::from),
        None => number_in(text, control.time, control.percent).map(|x| {
            let limits = (control.min.unwrap_or(f64::NEG_INFINITY), control.max.unwrap_or(f64::INFINITY));
            let x = clamp(if control.int { round(x) } else { x }, limits);
            if x.is_finite() { json_number(x) } else { number_text(x).into() }
        }),
    };
    let value = value.ok_or_else(|| misfit(&control, &raw))?;
    if control.from_picture.is_some() && !text.is_empty() {
        node.fields.insert("matchSource".into(), false.into());
    }
    match key {
        Some(key) if value == "" => drop(options_of(node).shift_remove(key)),
        Some(key) => {
            let number = value.as_str().filter(|_| control.numeric).map(|text| json_number(js_number(text)));
            options_of(node).insert(key.to_owned(), number.unwrap_or(value));
        }
        None => {
            if control.port == "language" {
                // A wired language is a choice (`audio_params.rs`).
                node.fields.insert("languagePicked".into(), value.clone());
            }
            node.fields.insert(control.port, if control.is_switch { value } else { crate::values::value_text(&value).into() });
        }
    }
    if let Some(step) = step {
        node.fields.insert(port.to_owned(), step.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu_time;
    use crate::setting_ports::is_setting_port;
    use serde_json::json;

    /// The filled step, or the code of the refusal.
    fn fill(ty: &str, model: &str, port: &str, text: &str) -> std::result::Result<Node, Option<ErrorCode>> {
        let catalog = json!({
            "image": [
                { "id": "pixels", "supported_parameters": { "resolutions": ["1024x1024", "768x1024"], "quality": ["low", "high"] } },
                { "id": "steps", "supported_parameters": { "resolutions": ["1k", "2k"], "aspect_ratio": ["auto", "1:1", "9:16"] } }
            ],
            "video": [{ "id": "clip", "supported_parameters": { "parameters": {
                "duration": { "options": ["4", "8"] }, "resolution": { "options": ["480p", "1080p"] }, "guidance": { "type": "number", "min": 0, "max": 1 }
            } } }],
            "audio": [{ "id": "voices", "supported_parameters": { "voices": ["ash", "nova"], "language": { "values": ["Auto", "German"] } } }]
        });
        let fields = json!({ "model": model, "modelOpts": { "quality": "low" } }).as_object().unwrap().clone();
        let mut node = Node { id: "n".into(), ty: ty.into(), name: None, fields, unknown: false };
        let kit = SettingKit::new(ty, model, Some(&catalog));
        fill_wired_settings(&mut node, &[(port.to_owned(), text.to_owned())], kit.as_ref()).map(|()| node).map_err(|e| e.code)
    }

    #[test]
    fn a_long_text_on_a_wire_is_read_at_once_whatever_it_is_made_of() {
        const LONG: usize = 30_000;
        let since = cpu_time::seconds();
        for part in ["1", " ", "\"", ".", ",", "1,", "1:", "1 ", "1 x ", "a", "é", "s ", "-", "_", "(1)", "1m", "min ", "portrait ", "16:9 ", "\u{a0}", "1.5k "] {
            let run = part.repeat(LONG / part.len());
            for text in [run.clone(), format!("{run}!"), format!("x{run}x"), format!("8{run}s"), format!("{run}\n9:16")] {
                let ports: [(&str, &str, &[&str]); 6] = [
                    ("image", "pixels", &["size", "seed", "modelOpts.quality"]), ("image", "steps", &["size", "aspect"]), ("edit", "steps", &["size"]),
                    ("tvideo", "clip", &["duration", "resolution", "modelOpts.guidance"]), ("tts", "voices", &["voice", "language", "speed"]), ("trim", "", &["start"]),
                ];
                for (ty, model, ports) in ports {
                    ports.iter().for_each(|port| drop(fill(ty, model, port, &text)));
                }
            }
        }
        assert!(cpu_time::seconds() - since < 120.0);
    }

    #[test]
    fn names_of_a_language_are_neither_ports_options_nor_choices() {
        for name in ["__proto__", "constructor", "toString", "length"] {
            assert!(!is_setting_port("image", name) && !is_setting_port(name, "size"));
            let refused = Some(ErrorCode::InvalidSetting);
            assert_eq!(fill("image", "pixels", &format!("modelOpts.{name}"), "low").unwrap_err(), refused);
            assert_eq!(fill("image", "pixels", "size", name).unwrap_err(), refused);
            assert_eq!(fill("image", name, "size", "1:1").unwrap_err(), refused);
        }
    }

    #[test]
    fn a_list_with_odd_values_in_it_is_read() {
        let fill = |ty: &str, listed: Value, port: &str, text: &str| {
            let rows = json!([{ "id": "odd", "supported_parameters": listed }]);
            let catalog = json!({ "video": rows, "audio": rows });
            let fields = json!({ "model": "odd" }).as_object().unwrap().clone();
            let mut node = Node { id: "n".into(), ty: ty.into(), name: None, fields, unknown: false };
            fill_wired_settings(&mut node, &[(port.to_owned(), text.to_owned())], SettingKit::new(ty, "odd", Some(&catalog)).as_ref()).map(|()| node.fields)
        };
        let style = json!({ "parameters": { "style": { "type": "select", "label": 5, "options": ["a", "b"] } } });
        let refused = fill("tvideo", style, "modelOpts.style", "nothing").unwrap_err();
        assert!(refused.message.starts_with("5 got “nothing” from its wire. Use one of these: a, b."), "{refused}");
        let speech = json!({ "language": { "values": ["Auto", "German"], "default": 5 } });
        assert_eq!(fill("tts", speech.clone(), "language", "german").unwrap()["language"], "German");
        let refused = fill("tts", speech, "language", "x y z").unwrap_err();
        assert!(refused.message.contains("Use one of these: 5, Auto, German."), "{refused}");
        let mood = json!({ "parameters": { "mood": { "type": "select", "options": ["a", "b"], "showWhen": { "constructor": ["x"] } } } });
        assert_eq!(fill("tvideo", mood, "modelOpts.mood", "b").unwrap()["modelOpts"], json!({ "mood": "b" }));
    }

    #[test]
    fn a_wire_changes_its_own_setting_and_no_other() {
        let node = fill("image", "pixels", "modelOpts.quality", "HIGH.").unwrap();
        assert_eq!(node.fields["modelOpts"], json!({ "quality": "high" }));
        let node = fill("image", "pixels", "size", "portrait").unwrap();
        assert_eq!((&node.fields["size"], &node.fields["modelOpts"]), (&json!("768x1024"), &json!({ "quality": "low" })));
    }
}
