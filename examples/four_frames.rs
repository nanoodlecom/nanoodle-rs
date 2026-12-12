//! From the project root, run cargo run --locked --example four_frames > stills.html
//! and open stills.html. The only download during the run is the sample clip.

use nanoodle::{materialize, run, Ctx};
use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let file = include_str!("inspect-four-frames.json");
    let graph = materialize(&serde_json::from_str(file)?)?;
    let result = run(&graph, &Ctx::new("", "")).map_err(|failure| failure.message)?;

    // outputs["Four stills"] holds the first image. Read each output port
    // on the frames node to see all four in playback order.
    let frames = &result.nodes["frames"].out;
    println!(
        r#"<!doctype html>
<html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Four moments in a video</title>
<style>
body {{ font: 1rem/1.5 system-ui; margin: auto; max-width: 64rem; padding: 1rem }}
main {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 22rem), 1fr)); gap: 1rem }}
figure {{ margin: 0 }} img {{ display: block; width: 100%; border-radius: .4rem }}
</style>
<h1>The lighthouse</h1>
<p>Compare the first and last shots. Which frame explains why the light came on?</p>
<main>"#
    );
    let descriptions = [
        "A dark lighthouse on a rocky island in the rain",
        "Waves breaking against the rocks below the unlit tower",
        "An orange paw turning a brass switch",
        "A bright beam shining out across the water",
    ];
    for (index, description) in descriptions.iter().enumerate() {
        let i = index + 1;
        let port = format!("frame{i}");
        let image = frames.get(&port).and_then(|v| v.as_str()).ok_or("missing frame")?;
        let jpeg = image.strip_prefix("data:image/jpeg;base64,").ok_or("expected JPEG")?;
        if !jpeg.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
            return Err("invalid JPEG encoding".into());
        }
        let seconds = index as f64 * 2.5;
        println!(
            r#"<figure><img src="{image}" alt="{description}"><figcaption>{seconds} s</figcaption></figure>"#,
        );
    }
    println!("</main></html>");
    Ok(())
}
