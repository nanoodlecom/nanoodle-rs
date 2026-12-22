use nanoodle::{CancelToken, RunOptions, Workflow};
use std::{error::Error, process::exit, time::Duration};

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).unwrap_or("greeting.json".into());
    let workflow = Workflow::load(path)?;
    for input in workflow.inputs() {
        println!("input {:?} is {}.{}", input.key, input.node_id, input.field);
    }

    let stop = CancelToken::new(); // clone it into another thread and call cancel()
    let options = RunOptions::new()
        .input("n2.text", "reader!")
        .setting("n3.sep", " — ")
        .timeout(Duration::from_secs(600))
        .cancel(&stop)
        .on_progress(|progress| eprintln!("{} {}", progress.event.kind(), progress.node_id));

    match workflow.run(options) {
        Ok(result) => {
            println!("{}", result.text("Greeting")?);
            println!("cost: ${}{}", result.cost_usd, if result.cost_exact { "" } else { " or more" });
        }
        Err(failure) => {
            eprintln!("{}: {failure}", failure.code.map_or("error", |code| code.as_str()));
            if let Some(result) = failure.result {
                eprintln!("cost so far: ${}", result.cost_usd);
                for (id, step) in &result.nodes {
                    if let Some(job) = &step.run_id {
                        eprintln!("{id}: look for job {job} before you run this again");
                    }
                }
            }
            exit(1);
        }
    }
    Ok(())
}
