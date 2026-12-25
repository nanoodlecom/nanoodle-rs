//! Opening a 3D file in a step that works here. When it cannot, the error
//! names what the file is and what the step opens.

use crate::{stop, ErrorCode, NanoodleError, Result};

/// How much of the start of a file is looked at.
const HEAD: usize = 400;

/// White space of JavaScript, in a byte.
fn is_space(byte: &u8) -> bool {
    matches!(byte, 9..=13 | b' ' | 0xa0)
}

/// "glb", "fbx" … by what is in the file, or "" when that does not tell.
pub(crate) fn mesh_format(bytes: &[u8]) -> &'static str {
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
        if triangles.is_some_and(|count| bytes.len() as u64 == 84 + 50 * u64::from(count)) { "stl" } else { "" }
    }
}

/// The kind of 3D file that the ending of a link names, or "".
fn format_of_link(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let ending = path.rsplit_once('.').map(|(_, ending)| ending).unwrap_or_default();
    ["glb", "gltf", "fbx", "obj", "stl", "ply", "usd", "usdz", "3mf", "blend", "zip"].into_iter()
        .find(|format| format.eq_ignore_ascii_case(ending)).unwrap_or_default()
}

fn wrong_format(format: &str, opens: &[&str]) -> NanoodleError {
    let written = |format: &str| if format == "gltf" { "glTF".to_owned() } else { format.to_uppercase() };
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
}
