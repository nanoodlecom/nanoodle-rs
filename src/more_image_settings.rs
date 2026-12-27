//! Settings of picture models that the catalog leaves out. The table is the
//! website's, `page-assets/image-settings.json`, shared unchanged by the
//! three executors. How one of its rows is written: `docs/SPEC-engine.md`.

use crate::image_options::{label_of, Declared, Scope};
use crate::unset::js_number;
use crate::values::json_number;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("page-assets/image-settings.json");

#[derive(Deserialize)]
struct Table<'t> {
    /// Row of settings → the models that have them, with a space between.
    #[serde(borrow)]
    settings: HashMap<&'t str, &'t str>,
    /// What the editor calls a setting whose key does not tell.
    names: HashMap<&'t str, &'t str>,
}

struct Rows {
    of_model: HashMap<&'static str, &'static str>,
    names: HashMap<&'static str, &'static str>,
}

fn rows() -> &'static Rows {
    static ROWS: OnceLock<Rows> = OnceLock::new();
    ROWS.get_or_init(|| {
        let Table { settings, names } = serde_json::from_str(TABLE).expect("image-settings.json is a table");
        Rows { of_model: settings.into_iter().flat_map(|(row, models)| models.split(' ').map(move |model| (model, row))).collect(), names }
    })
}

/// The settings that the table has for a model, by name.
pub(crate) fn more_options(model: &str) -> impl Iterator<Item = (&'static str, Declared)> {
    rows().of_model.get(model).into_iter().flat_map(|row| row.split(';')).map(read_option)
}

/// One setting, such as `+strength=0..1/0.05@0.8?mode=a|b$b*2`. What stands
/// behind the `$` is for the estimate, which this executor does not have.
fn read_option(text: &'static str) -> (&'static str, Declared) {
    let (scope, text) = match text.split_at(1) {
        ("+", rest) => (Scope::WithPicture, rest),
        ("-", rest) => (Scope::WithoutPicture, rest),
        _ => (Scope::Any, text),
    };
    let (key, rest) = text.split_once('=').expect("a setting has a name");
    let mut parts = rest.split('$').next().unwrap_or_default().split('?');
    let takes = parts.next().unwrap_or_default();
    let only = parts.filter_map(|pair| pair.split_once('=')).map(|(on, values)| (on.to_owned(), values.split('|').map(Value::from).collect())).collect();
    let label = rows().names.get(key).map_or_else(|| label_of(&spaced(key)), |name| (*name).to_owned());
    let own = Declared { label, more: true, scope, only, ..Declared::default() };
    let declared = match takes {
        "on" | "off" => Declared { is_switch: true, default: Some((takes == "on").into()), ..own },
        "text" => own,
        _ => match range(takes) {
            Some((range, step, usual)) => Declared { range: Some(range), int: step.fract() == 0.0, default: usual.map(json_number), ..own },
            None => {
                let values: Vec<&str> = takes.strip_prefix('#').unwrap_or(takes).split('|').collect();
                let usual = values.iter().find_map(|value| value.strip_prefix('*')).unwrap_or(values[0]);
                Declared {
                    numeric: takes.starts_with('#'), default: Some(usual).filter(|usual| !usual.is_empty()).map(Value::from),
                    values: Some(values.into_iter().map(|value| value.strip_prefix('*').unwrap_or(value).to_owned()).collect()), ..own
                }
            }
        },
    };
    (key, declared)
}

/// `min..max/step@default`, where the last two can be missing.
fn range(takes: &str) -> Option<((f64, f64), f64, Option<f64>)> {
    let (min, rest) = takes.split_once("..")?;
    let (rest, usual) = rest.split_once('@').map_or((rest, None), |(rest, usual)| (rest, Some(js_number(usual))));
    let (max, step) = rest.split_once('/').unwrap_or((rest, "1"));
    Some(((js_number(min), js_number(max)), js_number(step), usual))
}

/// "CFGScale" stays one word, and "seedCount" becomes two.
fn spaced(key: &str) -> String {
    let mut out = String::new();
    for c in key.chars() {
        if c.is_ascii_uppercase() && out.ends_with(|before: char| before.is_ascii_lowercase()) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_of_the_table_can_be_read() {
        assert!(rows().of_model.len() > 150);
        for (model, row) in &rows().of_model {
            for (name, option) in more_options(model) {
                assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !option.label.is_empty(), "{model}: {row}");
                if let Some((min, max)) = option.range {
                    assert!(min < max && option.default.as_ref().is_none_or(|usual| (min..=max).contains(&usual.as_f64().unwrap())), "{model}: {name}");
                }
                if let Some(values) = &option.values {
                    assert!(option.default.as_ref().is_none_or(|usual| values.iter().any(|value| usual == value)), "{model}: {name}");
                    assert!(!option.numeric || values.iter().all(|value| js_number(value).is_finite()), "{model}: {name}");
                }
            }
        }
    }

    #[test]
    fn a_row_says_what_a_setting_takes_and_when() {
        let (key, option) = read_option("+strength=0..1/0.05@0.8?mode=a|b?style=c$x*2");
        assert_eq!((key, option.range, option.int, option.default), ("strength", Some((0.0, 1.0)), false, Some(0.8.into())));
        assert_eq!(option.only, [("mode".to_owned(), vec!["a".into(), "b".into()]), ("style".to_owned(), vec!["c".into()])]);
        assert!(option.scope == Scope::WithPicture && option.more && option.label == "Strength");
        let (_, option) = read_option("upscaling_resize=#2|*4");
        assert_eq!((option.values, option.numeric, option.default), (Some(vec!["2".to_owned(), "4".to_owned()]), true, Some("4".into())));
        let (_, option) = read_option("seedCount=1..6@1");
        assert_eq!((option.label.as_str(), option.int), ("Seed Count", true));
        // A blank first choice leaves it to the model.
        assert_eq!(read_option("style=|a|b").1.default, None);
    }
}
