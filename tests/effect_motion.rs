//! The motion cards check settings before an earlier request can be sent.
//! Only the renderer sees which pixels are transparent.
mod common;

use common::{chat, chromium, graph, node, noise, on_path, Provider};
use nanoodle::{ErrorCode, RunOptions};
use serde_json::{json, Value};

#[test]
fn a_bad_transition_stops_the_workflow_before_a_request() {
    let provider = Provider::echo();
    let cases: [(&str, Value, &[&str], &str); 9] = [
        ("particlemorph", json!({"word":"A\nB"}), &[], "one line"),
        ("particlemorph", json!({"word":"🌸".repeat(65)}), &[], "64 characters"),
        ("particlemorph", json!({"mode":"scatter"}), &["art.image > film.image2"], "Only Morph"),
        ("particlemorph", json!({"fit":"stretch"}), &["art.image > film.image2"], "Auto-fit both"),
        ("particlemorph", json!({}), &["art.image > film.image2", "fit.text > film.fit"], "Auto-fit both"),
        // A model may return a partial plan. The other controls must be usable.
        ("particlemorph", json!({"scatter":"151"}), &["write.text > film.plan"], "Set scatter"),
        ("inktransition", json!({"plan":{"detail":"20"}}), &[], "Set edge detail"),
        ("inktransition", json!({"fit":"stretch"}), &[], "Fit picture"),
        ("inktransition", json!({"direction":"south", "plan":{"hold":40}}), &[], "ink direction"),
    ];
    for (ty, fields, links, message) in cases {
        let workflow = provider.workflow(graph(&[
            node("write", "llm", json!({"model":"demo", "prompt":"write"})),
            node("art", "upload", json!({"image":noise(12, 12, 255)})),
            node("fit", "text", json!({"text":"cover"})),
            node("film", ty, fields),
        ], links));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{message}: {failure}");
        assert_eq!(failure.node_id.as_deref(), Some("film"));
        assert!(failure.message.contains(message), "{message}: {failure}");
        assert!(failure.result.is_none());
        assert!(provider.requests().is_empty());
    }
}

#[test]
fn picture_fit_needs_an_end_wire_even_if_the_picture_is_optional() {
    let provider = Provider::echo();
    let film = node("film", "particlemorph", json!({}));
    let no_end = provider.workflow(graph(std::slice::from_ref(&film), &[]));
    assert!(no_end.find_setting("film.morphFit").is_err());
    for optional in [true, false] {
        let end = node("end", "upload", json!({"optional":optional}));
        let workflow = provider.workflow(graph(&[end, film.clone()], &["end.image > film.image2"]));
        let fit = workflow.find_setting("film.morphFit").unwrap();
        assert_eq!(fit.options, ["auto", "original"]);
        assert_eq!(fit.default, Some(json!("original")));
        assert_eq!(workflow.find_setting("film.word").is_ok(), optional);
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_complete_director_plan_and_a_partial_text_plan_override_their_controls() {
    if chromium().is_none() || on_path("ffmpeg").is_none() { return; }
    let edit = "--- a/motion.json\n+++ b/motion.json\n@@ -2 +2 @@\n-  \"scatter\": 83,\n+  \"scatter\": 30,";
    let provider = Provider::start(move |_| chat(edit, 0.0));
    let workflow = provider.workflow(graph(&[
        node("d", "motiondirector", json!({"model":"demo", "target":"particlemorph", "plan":{"duration":1}, "prompt":"Reduce scatter."})),
        node("plan", "text", json!({"text":"{\"direction\":\"center\",\"playback\":\"once\"}"})),
        node("end", "upload", json!({"image":noise(32, 32, 255)})),
        // The director replaces all movement settings. An end picture replaces the word.
        node("morph", "particlemorph", json!({"plan":"bad", "duration":0, "seed":-1, "word":"A\nB"})),
        node("ink", "inktransition", json!({"duration":"1", "fit":"contain", "direction":"bad"})),
    ], &["d.text > morph.plan", "end.image > morph.image2", "plan.text > ink.plan", "end.image > ink.image2"]));
    let result = workflow.run(RunOptions::new().max_concurrency(1)).unwrap();
    for id in ["morph", "ink"] {
        assert!(result.nodes[id].out["video"].as_str().unwrap().starts_with("data:video/mp4;base64,"));
    }
    assert_eq!((result.cost_usd, result.cost_exact), (0.0, true));
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn a_fully_transparent_destination_is_an_error_in_the_film_step() {
    if chromium().is_none() || on_path("ffmpeg").is_none() { return; }
    let provider = Provider::echo();
    let workflow = provider.workflow(graph(&[
        node("end", "upload", json!({"image":noise(16, 16, 0)})),
        node("film", "particlemorph", json!({"duration":1})),
    ], &["end.image > film.image2"]));
    let failure = workflow.run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::MediaFailed), "{failure}");
    assert!(failure.message.contains("fully transparent"), "{failure}");
    assert!(provider.requests().is_empty());
}
