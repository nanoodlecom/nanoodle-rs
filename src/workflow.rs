//! The library's front door: load a workflow, look at it, run it.

use crate::client::DEFAULT_BASE_URL;
use crate::engine::{execute, Listener, DEFAULT_MAX_CONCURRENCY};
use crate::graph::{from_value, parse_graph_json, Graph, Warning};
use crate::io::{derive_inputs, derive_outputs, derive_settings, find_input, find_setting, Input, Output, Setting};
use crate::model_lists::with_model_lists;
use crate::preflight::{plan, Supplied};
use crate::result::{finish, RunResult};
use crate::stop::{self, CancelToken, Deadline, Stop};
use crate::{share, Ctx, ErrorCode, NanoodleError, Progress, Result, RunFailure};
use serde_json::Value;
use std::fmt;
use std::path::Path;
use std::time::Duration;

/// A saved graph, ready to be looked at and run any number of times.
///
/// ```
/// use nanoodle::{RunOptions, Workflow};
///
/// let workflow = Workflow::from_json(r#"{
///     "nodes": [
///         {"id": "who", "type": "text", "name": "Name", "fields": {"text": "world"}},
///         {"id": "hello", "type": "text", "fields": {"text": "Hello"}},
///         {"id": "both", "type": "join", "name": "Greeting", "fields": {"sep": ", "}}
///     ],
///     "links": [
///         {"from": {"node": "hello", "port": "text"}, "to": {"node": "both", "port": "a"}},
///         {"from": {"node": "who", "port": "text"}, "to": {"node": "both", "port": "b"}}
///     ]
/// }"#)?;
/// assert_eq!(workflow.inputs()[0].key, "Name");
/// assert_eq!(workflow.outputs()[0].key, "Greeting");
///
/// let result = workflow.run(RunOptions::new().input("Name", "Ada"))?;
/// assert_eq!(result.text("Greeting")?, "Hello, Ada");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Workflow {
    graph: Graph,
    ctx: Ctx,
}

impl Workflow {
    /// Load a graph file, or a nanoodle share link. A link that holds the
    /// graph is read without the network; a short link is followed first.
    ///
    /// Steps that call NanoGPT use the key in `NANOGPT_API_KEY`, unless
    /// [`Workflow::api_key`] or [`Workflow::with_ctx`] gives another.
    pub fn load(source: impl AsRef<str>) -> Result<Self> {
        let source = source.as_ref();
        if share::is_share_ref(source) {
            return Ok(Self::from_graph(share::decode(source)?));
        }
        Self::from_file(source).map_err(|mut error| {
            if error.code == Some(ErrorCode::FileNotFound) && ["#g=", "#j=", "#a="].iter().any(|mark| source.contains(mark)) {
                error.message.push_str(" — to open a share link, include https:// at the start");
            }
            error
        })
    }

    /// Load a graph file by its path, whatever the path looks like.
    ///
    /// ```
    /// let folder = std::path::PathBuf::from("examples");
    /// let workflow = nanoodle::Workflow::from_file(folder.join("greeting.json"))?;
    /// # Ok::<(), nanoodle::NanoodleError>(())
    /// ```
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|e| NanoodleError::unreadable(format_args!("cannot read {}", path.display()), &e))?;
        Ok(Self::from_graph(from_value(parse_graph_json(&bytes, &path.to_string_lossy())?)?))
    }

    /// Load a graph from its JSON text.
    pub fn from_json(json: &str) -> Result<Self> {
        Ok(Self::from_graph(from_value(parse_graph_json(json.as_bytes(), "graph JSON")?)?))
    }

    /// Use a graph that was built or loaded with [`materialize`](crate::materialize).
    pub fn from_graph(graph: Graph) -> Self {
        let key = std::env::var("NANOGPT_API_KEY").unwrap_or_default();
        Workflow { graph, ctx: Ctx::new(DEFAULT_BASE_URL, key.trim()) }
    }

    /// Use this NanoGPT key. Space around it, such as the line break at the
    /// end of a file, is ignored.
    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.ctx.api_key = key.into().trim().to_owned();
        self
    }

    /// Use this client: another address, a model catalog, polling limits.
    ///
    /// ```
    /// use nanoodle::{Ctx, Workflow};
    ///
    /// let mut ctx = Ctx::new("https://nano-gpt.com", "my key");
    /// ctx.polling.video_timeout = None;
    /// let workflow = Workflow::from_json(r#"{"nodes":[]}"#)?.with_ctx(ctx);
    /// # Ok::<(), nanoodle::NanoodleError>(())
    /// ```
    pub fn with_ctx(mut self, ctx: Ctx) -> Self {
        self.ctx = ctx;
        self
    }

    /// The graph itself: its steps and wires.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// What the graph's author should look at. It still loaded.
    pub fn warnings(&self) -> &[Warning] {
        &self.graph.warnings
    }

    /// What the workflow asks its user for.
    pub fn inputs(&self) -> Vec<Input> {
        derive_inputs(&self.graph, self.ctx.catalog.as_ref())
    }

    /// The input that goes by this name in [`RunOptions::input`].
    pub fn find_input(&self, name: &str) -> Result<Input> {
        find_input(&self.graph, self.ctx.catalog.as_ref(), name)
    }

    /// What it makes.
    pub fn outputs(&self) -> Vec<Output> {
        derive_outputs(&self.graph)
    }

    /// Stored choices, such as models, that a run can override.
    pub fn settings(&self) -> Vec<Setting> {
        derive_settings(&self.graph)
    }

    /// The setting that goes by this name in [`RunOptions::setting`].
    pub fn find_setting(&self, name: &str) -> Result<Setting> {
        find_setting(&self.graph, name)
    }

    /// Check everything, then run every step.
    ///
    /// Fails before anything is sent or billed when a name or value is wrong
    /// or a step is certain to fail. A failure after that carries what the
    /// run made and spent in [`RunFailure::result`].
    pub fn run(&self, options: RunOptions) -> std::result::Result<RunResult, RunFailure> {
        run_graph(&self.graph, &self.ctx, options)
    }
}

impl fmt::Debug for Workflow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Workflow({} nodes, {} links)", self.graph.nodes.len(), self.graph.links.len())
    }
}

/// How to run a workflow. Everything is optional.
///
/// ```
/// use nanoodle::{RunOptions, Workflow};
/// use std::time::Duration;
///
/// let workflow = Workflow::from_json(r#"{"nodes":[{"id":"t","type":"text","fields":{"text":"hi"}}]}"#)?;
/// let mut seen = Vec::new();
/// let options = RunOptions::new()
///     .timeout(Duration::from_secs(600))
///     .max_concurrency(4)
///     .on_progress(|progress| seen.push(progress.event.kind()));
/// workflow.run(options)?;
/// assert_eq!(seen, ["node-start", "node-done"]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct RunOptions<'a> {
    inputs: Vec<(String, Value)>,
    settings: Vec<(String, Value)>,
    defaults: bool,
    timeout: Option<Duration>,
    cancel: CancelToken,
    max_concurrency: usize,
    listener: Option<Listener<'a>>,
}

impl Default for RunOptions<'_> {
    fn default() -> Self {
        RunOptions {
            inputs: Vec::new(),
            settings: Vec::new(),
            defaults: true,
            timeout: None,
            cancel: CancelToken::new(),
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            listener: None,
        }
    }
}

impl<'a> RunOptions<'a> {
    /// The stored values, no time limit, [`DEFAULT_MAX_CONCURRENCY`] steps at once.
    pub fn new() -> Self {
        Self::default()
    }

    /// Supply one input: text, a number, or media from
    /// [`media_from_file`](crate::media_from_file) or a URL. It goes by its
    /// key, `nodeId.field`, the node's id or name, or its label.
    pub fn input(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.inputs.push((name.into(), value.into()));
        self
    }

    /// Override one setting. It goes by `nodeId.field`, "Step name.field",
    /// or its field or label when only one step has it.
    pub fn setting(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.settings.push((name.into(), value.into()));
        self
    }

    /// Whether to fill inputs nobody supplied with their defaults. On unless
    /// turned off; without it a blank field stays blank.
    pub fn defaults(mut self, fill: bool) -> Self {
        self.defaults = fill;
        self
    }

    /// Stop the run after this long. Zero is no limit.
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit).filter(|limit| !limit.is_zero());
        self
    }

    /// Let this token stop the run.
    pub fn cancel(mut self, token: &CancelToken) -> Self {
        self.cancel = token.clone();
        self
    }

    /// The most steps to run at once.
    pub fn max_concurrency(mut self, steps: usize) -> Self {
        self.max_concurrency = steps;
        self
    }

    /// Hear about each step as it happens. The calls come from the run's
    /// threads, one at a time, and the steps wait for them.
    pub fn on_progress(mut self, listener: impl FnMut(&Progress) + Send + 'a) -> Self {
        self.listener = Some(Box::new(listener));
        self
    }
}

/// Run a graph with its stored values. [`Workflow::run`] takes inputs,
/// settings and limits too.
pub fn run(graph: &Graph, ctx: &Ctx) -> std::result::Result<RunResult, RunFailure> {
    run_graph(graph, ctx, RunOptions::default())
}

fn run_graph(graph: &Graph, ctx: &Ctx, options: RunOptions) -> std::result::Result<RunResult, RunFailure> {
    let RunOptions { inputs, settings, defaults, timeout, cancel, max_concurrency, listener } = options;
    if max_concurrency == 0 {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "max_concurrency expects a whole number of steps, 1 or more").into());
    }
    let stop = Stop::new(cancel, timeout.and_then(|limit| Deadline::after(limit, "run")));
    let mut with_lists = None;
    let (plan, asked) = {
        // Trying out an encoder takes a moment, and can be stopped too.
        let _current = stop::enter(stop.clone());
        let mut plan = plan(graph, ctx, Supplied { inputs, settings, defaults })?;
        let missing = plan.missing_lists(ctx.catalog.as_ref());
        if !missing.is_empty() && stop.run_reason().is_none() {
            let ctx = with_lists.insert(with_model_lists(ctx, &missing));
            if stop.run_reason().is_none() {
                plan.check_with_lists(ctx, ctx.catalog.as_ref())?;
            }
        }
        if let Some(error) = plan.check_sounds(with_lists.as_ref().unwrap_or(ctx).catalog.as_ref()).err().filter(|_| stop.run_reason().is_none()) {
            return Err(error.into());
        }
        (plan, missing)
    };
    let ctx = with_lists.as_ref().unwrap_or(ctx);
    let outcome = execute(&plan, ctx, &asked, &stop, max_concurrency, listener);
    finish(&plan, outcome, stop.run_reason())
}
