//! A synchronous model endpoint selected by the application for one step.
//! The graph supplies inputs and settings. It never supplies this address,
//! the headers, or a choice of which connection to use.
use crate::client::{Redirects, Request, USER_AGENT};
use crate::{Ctx, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::sync::Arc;
use url::{Host, Url};

type Convert = Arc<dyn Fn(&mut Value) -> Result<()> + Send + Sync>;

/// A fixed POST address for an individual model step. Install it on a
/// [`Ctx`] with [`Ctx::set_model_endpoint`]. This is a host-side option.
/// Loading a workflow can never opt into it or set its headers.
///
/// The server must return a complete answer (or standard chat completion
/// stream). Supply inline media rather than job IDs or private file links.
/// The usual delivery, cancellation, size checks and cost accounting apply.
/// A model catalog, if needed, must be supplied by the application.
#[derive(Clone)]
pub struct ModelEndpoint {
    pub(crate) url: String,
    headers: Vec<(&'static str, String)>,
    request: Option<Convert>,
    response: Option<Convert>,
}

impl ModelEndpoint {
    /// An HTTPS endpoint, or HTTP on loopback for a local model.
    /// The address may not contain credentials, a query or a fragment.
    pub fn new(address: &str) -> Result<Self> {
        let invalid = || {
            NanoodleError::with_code(
                ErrorCode::InvalidSetting,
                "use a fixed HTTPS model endpoint without credentials, query or fragment",
            )
        };
        let url = Url::parse(address).map_err(|_| invalid())?;
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain("localhost")) => true,
            _ => false,
        };
        if !(url.scheme() == "https" || url.scheme() == "http" && local)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        Ok(Self {
            url: url.into(),
            headers: Vec::new(),
            request: None,
            response: None,
        })
    }

    /// Add an authentication or API version header. It is used only for
    /// POSTs to this address. No redirects are followed.
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        if ureq::http::HeaderName::try_from(name).is_err()
            || ureq::http::HeaderValue::try_from(&value).is_err()
            || matches!(
                name.to_ascii_lowercase().as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection" | "content-type"
            )
        {
            return Err(NanoodleError::with_code(
                ErrorCode::InvalidSetting,
                "invalid model endpoint header",
            ));
        }
        self.headers.push((name, value));
        Ok(self)
    }

    /// Adapt the JSON body, or the fields of a transcription upload, before
    /// sending. The function has no access to the authorization headers.
    pub fn map_request(
        mut self,
        convert: impl Fn(&mut Value) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.request = Some(Arc::new(convert));
        self
    }

    /// Convert a successful JSON answer into the shape expected by the
    /// step. A binary answer such as speech passes through unchanged.
    pub fn map_response(
        mut self,
        convert: impl Fn(&mut Value) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.response = Some(Arc::new(convert));
        self
    }

    pub(crate) fn prepare(&self, body: &Value) -> Result<Value> {
        let mut body = body.clone();
        if let Some(convert) = &self.request {
            convert(&mut body)?;
        }
        Ok(body)
    }

    pub(crate) fn convert(&self, answer: &mut Value) -> Result<()> {
        self.response
            .as_ref()
            .map_or(Ok(()), |convert| convert(answer))
    }

    pub(crate) fn post(&self, content_type: &str, body: Vec<u8>) -> Request {
        let mut request =
            Request::post(&self.url, content_type, body).header("User-Agent", USER_AGENT);
        request.redirects = Redirects::Manual;
        request.headers.extend(self.headers.iter().cloned());
        request
    }

    /// Error bodies can echo keys or payloads. A third party's errors
    /// must never be attributed to the default provider.
    pub(crate) fn refusal(&self, status: u16) -> NanoodleError {
        let (code, message) = match status {
            401 | 403 => (
                ErrorCode::Auth,
                "check this provider's API key and model access",
            ),
            402 => (ErrorCode::Funds, "check this provider's balance"),
            429 => (ErrorCode::Http, "check the rate limit or quota"),
            300..=399 => (ErrorCode::Redirect, "the model request was not redirected"),
            _ => (ErrorCode::Http, "check the model, inputs and settings"),
        };
        NanoodleError::with_code(
            code,
            format!("{} answered HTTP {status} — {message}", self.url),
        )
    }
}

impl Ctx {
    /// The model receiving this step's inputs. The default and a per-step
    /// model may be on opposite sides of the user's network.
    pub(crate) fn model_address(&self, id: &str) -> &str {
        self.endpoints.get(id).map_or(&self.base_url, |endpoint| &endpoint.url)
    }

    /// Route this step's model calls to a fixed synchronous endpoint. Use
    /// for chat, image, speech or transcription steps only. Other steps keep
    /// using the original client and cannot inherit the endpoint's headers.
    pub fn set_model_endpoint(&mut self, node_id: impl Into<String>, endpoint: ModelEndpoint) {
        self.endpoints.insert(node_id.into(), endpoint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{graph, node, Provider, Reply};
    use serde_json::json;

    fn ask(id: &str) -> Value {
        node(id, "llm", json!({"model":"same-model","prompt":"hello"}))
    }

    fn at(provider: &Provider) -> ModelEndpoint {
        ModelEndpoint::new(&format!("{}/complete", provider.url))
            .unwrap()
            .header("Authorization", "Bearer second-key")
            .unwrap()
            .map_request(|body| {
                *body = json!({"name":body["model"],"text":body["messages"][1]["content"]});
                Ok(())
            })
            .map_response(|answer| {
                *answer = json!({"choices":[{"message":{"content":answer["result"]}}]});
                Ok(())
            })
    }

    #[test]
    fn two_steps_use_separate_logins_and_only_stated_costs_count() {
        let first = Provider::echo();
        let other = Provider::start(|_| json!({"result":"from the other server"}));
        let mut ctx = first.ctx();
        ctx.set_model_endpoint("b", at(&other));
        let workflow = first
            .workflow(graph(&[ask("a"), ask("b")], &["a.text > b.prompt"]))
            .with_ctx(ctx);
        let result = workflow.run(Default::default()).unwrap();
        assert_eq!(result.text("b").unwrap(), "from the other server");
        assert_eq!(result.cost_usd, 0.01);
        assert!(!result.cost_exact);
        assert_eq!(first.routes(), ["POST /api/v1/chat/completions"]);
        assert_eq!(
            first.requests()[0].header("authorization"),
            Some("Bearer test-key")
        );
        assert_eq!(other.routes(), ["POST /complete"]);
        let request = &other.requests()[0];
        assert_eq!(request.header("authorization"), Some("Bearer second-key"));
        assert_eq!(request.header("x-api-key"), None);
        assert_eq!(
            request.body,
            json!({"name":"same-model","text":"same-model"})
        );
    }

    #[test]
    fn the_default_key_is_only_required_for_steps_using_it() {
        let first = Provider::echo();
        let other = Provider::start(|_| json!({"result":"ok"}));
        let mut ctx = Ctx::new(&first.url, "");
        ctx.set_model_endpoint("b", at(&other));
        let result = first
            .workflow(graph(&[ask("a"), ask("b")], &[]))
            .with_ctx(ctx)
            .run(Default::default());
        assert_eq!(result.unwrap_err().code, Some(ErrorCode::NoKey));
        assert!(first.routes().is_empty() && other.routes().is_empty());
        let mut ctx = Ctx::new(&first.url, "");
        ctx.set_model_endpoint("b", at(&other));
        let workflow = first.workflow(graph(&[ask("b")], &[])).with_ctx(ctx);
        assert_eq!(
            workflow.run(Default::default()).unwrap().text("b").unwrap(),
            "ok"
        );
        assert!(first.routes().is_empty());
        assert_eq!(other.routes(), ["POST /complete"]);
    }

    #[test]
    fn no_retry_redirect_or_error_body_in_the_report() {
        let first = Provider::echo();
        for reply in [
            Reply::redirect(307, "/elsewhere"),
            Reply {
                status: 400,
                body: json!({"error":"second-key"}),
                ..Reply::default()
            },
        ] {
            let other = Provider::start(move |_| Reply {
                status: reply.status,
                body: reply.body.clone(),
                headers: reply.headers.clone(),
                ..Reply::default()
            });
            let mut ctx = first.ctx();
            ctx.set_model_endpoint("b", at(&other));
            let err = first
                .workflow(graph(&[ask("b")], &[]))
                .with_ctx(ctx)
                .run(Default::default())
                .unwrap_err();
            assert!(
                !err.message.contains("second-key") && err.message.contains("HTTP"),
                "{}",
                err.message
            );
            assert_eq!(other.routes(), ["POST /complete"]);
            assert!(first.routes().is_empty());
        }
    }

    #[test]
    fn rejects_insecure_addresses_and_invalid_headers_before_sending() {
        for url in [
            "http://example.org/x",
            "https://user:pass@example.org",
            "https://example.org?token=a",
            "file:///tmp/file",
        ] {
            assert!(ModelEndpoint::new(url).is_err());
        }
        for (name, value) in [
            ("Host", "other"),
            ("authorization", "secret\nheader"),
            ("invalid name", "key"),
        ] {
            assert!(ModelEndpoint::new("https://example.org")
                .unwrap()
                .header(name, value)
                .is_err());
        }
    }
}
