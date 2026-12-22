use nanoodle::{RunOptions, Workflow};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workflow = Workflow::load("greeting.json")?;
    let result = workflow.run(RunOptions::new().input("n2.text", "reader!"))?;
    println!("{}", result.text("Greeting")?);
    Ok(())
}
