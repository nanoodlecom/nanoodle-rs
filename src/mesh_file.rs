//! What kind of 3D file something is, and opening one in a step that works
//! here. When it cannot, the error names what the file is and what the step
//! opens.

use crate::media::data_url_bytes;
use crate::values::{has_prefix, truthy, value_text};
use crate::wording::is_word;
use crate::{stop, ErrorCode, NanoodleError, Node, Result};

/// How much of the start of a file is looked at.
const HEAD: usize = 400;

/// White space of JavaScript, in a byte.
fn is_space(byte: &u8) -> bool {
    matches!(byte, 9..=13 | b' ' | 0xa0)
}

/// "glb", "fbx" … by what is in the file, or "" when that does not tell.
pub(crate) fn mesh_format(bytes: &[u8]) -> &'static str {
    format_by_start(bytes, bytes.len() as u64)
}

/// The same with only the start of a file of this size.
fn format_by_start(bytes: &[u8], size: u64) -> &'static str {
    let head = &bytes[..bytes.len().min(HEAD)];
    let starts = |text: &[u8]| head.starts_with(text);
    let has = |text: &[u8]| head[4..].windows(text.len()).any(|part| part == text);
    let is_word = |rest: &[u8], word: &[u8]| rest.strip_prefix(word).and_then(<[u8]>::first).is_some_and(is_space);
    let filled = |rest: &[u8]| rest.iter().position(|byte| !is_space(byte)).unwrap_or(rest.len());
    if starts(b"glTF") {
        "glb"
    } else if starts(b"Kaydara FBX") || starts(b"; FBX") {
        "fbx"
    } else if is_word(head, b"ply") {
        "ply"
    } else if starts(b"BLENDER") {
        "blend"
    } else if starts(b"PK\x03\x04") {
        // The names of the files in it tell.
        if has(b".usd") { "usdz" } else if has(b"[Content_Types]") || has(b"3D/") { "3mf" } else { "zip" }
    } else if head.get(filled(head)) == Some(&b'{') {
        "gltf"
    } else if is_word(head, b"solid") {
        "stl"
    } else {
        // An OBJ file can begin with comments.
        let mut rest = head;
        while rest.starts_with(b"#") {
            let Some(end) = rest.iter().position(|byte| *byte == b'\n') else { break };
            rest = &rest[end + 1..];
            rest = &rest[filled(rest)..];
        }
        if [&b"mtllib"[..], b"o", b"g", b"v"].iter().any(|word| is_word(rest, word)) {
            return "obj";
        }
        // A binary STL has no mark, but its size follows from its number of
        // triangles.
        let triangles = bytes.get(80..84).map(|count| u32::from_le_bytes(count.try_into().expect("four bytes")));
        if triangles.is_some_and(|count| size == 84 + 50 * u64::from(count)) { "stl" } else { "" }
    }
}

/// The kind of 3D file that the ending of a link names, or "".
fn format_of_link(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let ending = path.rsplit_once('.').map(|(_, ending)| ending).unwrap_or_default();
    ["glb", "gltf", "fbx", "obj", "stl", "ply", "usd", "usdz", "3mf", "blend", "zip"].into_iter()
        .find(|format| format.eq_ignore_ascii_case(ending)).unwrap_or_default()
}

/// What a 3D input holds, or "": its first bytes say so, else the ending of
/// its name, the type in its `data:` URL, or the ending of its link.
pub(crate) fn held_mesh(node: &Node) -> &'static str {
    let url = node.fields.get("model").map(value_text).unwrap_or_default();
    let content = url.split_once(',').filter(|_| has_prefix(&url, "data:"));
    let start = content.filter(|(head, _)| head.len() >= 7 && head.to_ascii_lowercase().ends_with(";base64")).and_then(|(_, data)| {
        // A large file is not decoded for its first bytes.
        let start = data.get(..HEAD.div_ceil(3) * 4).unwrap_or(data);
        let padding = data.bytes().rev().take(2).take_while(|byte| *byte == b'=').count();
        Some((data_url_bytes(&format!("data:;base64,{start}")).ok()?.0, (data.len() as u64 / 4 * 3).saturating_sub(padding as u64)))
    });
    let by_content = start.map_or("", |(bytes, size)| format_by_start(&bytes, size));
    let name = truthy(node.fields.get("modelFile")).and_then(|file| truthy(file.get("name"))).map(value_text);
    let named = format_of_link(name.as_deref().unwrap_or(if has_prefix(&url, "data:") { "" } else { &url }));
    // A zip can hold anything, and nobody says who opens the older kinds of
    // USD.
    let named = if matches!(named, "usd" | "zip") { "" } else { named };
    [by_content, named].into_iter().find(|format| !format.is_empty()).unwrap_or_else(|| format_of_type(&url))
}

/// The kind of 3D file that the type of a `data:` URL names, or "".
fn format_of_type(url: &str) -> &'static str {
    let url = url.get(..60).unwrap_or(url).to_ascii_lowercase();
    let Some(ty) = ["data:model/", "data:application/"].iter().find_map(|start| url.strip_prefix(start)) else { return "" };
    let ty = ty.strip_prefix("x-").unwrap_or(ty);
    let ends = |rest: &str| !rest.starts_with(is_word);
    let found = ["gltf", "ply", "fbx", "obj", "stl"].into_iter().find_map(|format| Some((format, ty.strip_prefix(format)?)));
    match found {
        Some((_, rest)) if rest.strip_prefix("-binary").is_some_and(ends) => "glb",
        Some((format, rest)) if ends(rest) => format,
        _ => "",
    }
}

/// How the name of a format is written.
pub(crate) fn written(format: &str) -> String {
    if format == "gltf" { "glTF".into() } else { format.to_uppercase() }
}

fn wrong_format(format: &str, opens: &[&str]) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MediaFailed, format!(
        "this 3D file is {}, and this step opens {} — use a GLB file, or set the step that made it to export GLB",
        written(format), opens.iter().map(|format| written(format)).collect::<Vec<_>>().join(", ")
    ))
}

/// Read the 3D file at `source`, a `data:` URL or a link, and work on it.
/// `opens` are the formats that `work` can read.
pub(crate) fn open_mesh<T>(source: &str, opens: &[&str], read: impl FnOnce(&str) -> Result<Vec<u8>>, work: impl FnOnce(Vec<u8>) -> Result<T>) -> Result<T> {
    let bytes = read(source).map_err(|error| match error.code {
        Some(ErrorCode::Download) => NanoodleError { message: format!(
            "the 3D file behind this link cannot be read ({}) — save the file, then upload it in a 3D input",
            error.message.split_once(": ").map_or(error.message.as_str(), |(_, why)| why)
        ), ..error }.with_url(source),
        _ => error,
    })?;
    let format = mesh_format(&bytes);
    if !format.is_empty() && !opens.contains(&format) {
        return Err(wrong_format(format, opens));
    }
    work(bytes).map_err(|error| {
        let named = if format.is_empty() { format_of_link(source) } else { "" };
        if !named.is_empty() && !opens.contains(&named) && stop::current().check().is_ok() { wrong_format(named, opens) } else { error }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_first_bytes() {
        let stl = [&[7; 80][..], &2_u32.to_le_bytes(), &[1; 100]].concat();
        for (bytes, format) in [
            (&b"glTF\x02\0\0\0"[..], "glb"), (b"Kaydara FBX Binary  \0", "fbx"), (b"; FBX 7.4.0 project file", "fbx"),
            (b"ply\nformat ascii 1.0", "ply"), (b"plywood", ""), (b"BLENDER-v300", "blend"),
            (b"PK\x03\x04....model.usdc", "usdz"), (b"PK\x03\x04....[Content_Types].xml", "3mf"), (b"PK\x03\x04....a.txt", "zip"),
            (b" \n\t{\"asset\":{}}", "gltf"), (b"solid cube\n", "stl"), (b"solidcube", ""), (&stl, "stl"), (&stl[1..], ""),
            (b"# made by hand\n\n# twice\nmtllib a.mtl\n", "obj"), (b"v 0 0 0\n", "obj"), (b"vn 0 0 0\n", ""), (b"# only a comment", ""), (b"", ""),
        ] {
            assert_eq!(mesh_format(bytes), format, "{:?}", String::from_utf8_lossy(&bytes[..bytes.len().min(30)]));
        }
        assert_eq!(["https://a.b/x.FBX?sig=1.glb", "https://a.b/x", "https://a.b/x.usd#top"].map(format_of_link), ["fbx", "", "usd"]);
    }

    fn held(model: &str) -> &'static str {
        let fields = serde_json::Map::from_iter([("model".to_owned(), model.into())]);
        held_mesh(&Node { id: "m".into(), ty: "mupload".into(), fields, name: None, unknown: false })
    }

    #[test]
    fn the_kind_of_a_held_file() {
        let data = |bytes: &[u8]| crate::media::bytes_to_data_url(bytes, Some("application/octet-stream"));
        for (bytes, kind) in [
            ("glTF\x02\0\0\0", "glb"), ("; FBX 7.7.0", "fbx"), ("ply\nformat ascii 1.0", "ply"), ("BLENDER-v300", "blend"),
            ("PK\x03\x04....scene.usdc", "usdz"), ("PK\x03\x04....3D/3dmodel.model", "3mf"), ("PK\x03\x04....a.txt", "zip"),
            (" \n{\"asset\":{}}", "gltf"), ("solid part\n", "stl"), ("# made by hand\n\n#\nv 0 0 0", "obj"), ("nothing known", ""),
        ] {
            assert_eq!(held(&data(bytes.as_bytes())), kind, "{bytes}");
        }
        for (model, kind) in [
            // One that is not base64 goes by its type.
            ("data:model/gltf+json,%7B%7D", "gltf"), ("data:application/x-ply;base64,AAAA", "ply"),
            // Endings that say nothing.
            ("https://cdn.example/a.zip", ""), ("https://cdn.example/a.usd", ""), ("https://cdn.example/a?x=b.stl", ""),
            ("https://cdn.example/a.GLB#top", "glb"), ("", ""),
        ] {
            assert_eq!(held(model), kind, "{model}");
        }
        let mut stl = vec![0_u8; 84 + 50 * 400_000];
        stl[80..84].copy_from_slice(&400_000_u32.to_le_bytes());
        assert_eq!(held(&data(&stl)), "stl");
    }
}
