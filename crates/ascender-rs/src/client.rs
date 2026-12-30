use std::sync::Arc;
use std::time::Duration;

use http_rs::engine::{Call, Credentials, Engine, Payload, describe};
use http_rs::port::HttpSenderPort;
use http_rs::spec::{Auth, HttpSpec, Retry};
use http_rs::template::Scope;
use secrets_rs::SecretsPort;
use serde_json::{Map, Value, json};
use tracing::warn;

use crate::port::{
    AutomationPort, JobState, JobTemplate, LaunchError, LaunchFuture, Launched, RunnerFuture,
};
use crate::runner::Runner;

// AutomationPort over the REST API that Ascender and AWX share (/api/v2), sent
// through the request engine of http-rs: its credentials, TLS and proxy rules
// are the same ones that every other request has, decided in one place.
pub struct Ascender {
    http: Arc<dyn HttpSenderPort>,
    secrets: Arc<dyn SecretsPort>,
    engine: Engine,
}

const TIMEOUT: Duration = Duration::from_secs(30);

// Small pages: http-rs keeps the first KEPT bytes of an answer, and a page that
// was cut would be no JSON.
const PAGE_SIZE: usize = 50;
const MAX_PAGES: usize = 40;

// How much of an answer http-rs keeps (KEPT_BODY_BYTES there). One this long
// may have lost its end.
const KEPT: usize = 1024 * 1024;

const JSON: &str = "application/json";
// Any type: the controller picks the format by the address (`?format=txt`), and
// answers 406 to a request for text that only accepts JSON.
const ANY: &str = "*/*";

// How a request failed, by what is known of its effect.
enum Failure {
    // It never left this process.
    NotSent(String),
    // The controller answered with an error status.
    Answered(u16, String),
    // It left, and what came back, if anything did, says nothing.
    Unclear(String),
}

impl Failure {
    // For the requests that only read, where the reason is all that matters.
    fn text(self) -> String {
        match self {
            Failure::NotSent(e) | Failure::Answered(_, e) | Failure::Unclear(e) => e,
        }
    }
}

impl Ascender {
    // `user_agent` is the `<service>/<version>` that the log of the controller
    // shows for these requests.
    pub fn new(
        http: Arc<dyn HttpSenderPort>,
        secrets: Arc<dyn SecretsPort>,
        user_agent: impl Into<String>,
    ) -> Self {
        Self {
            http,
            secrets,
            engine: Engine::new(user_agent),
        }
    }

    // One request, tried once: the callers decide what trying again means. The
    // answer is the text of the body.
    //
    // It is built by the engine and sent here, instead of leaving both to
    // `Engine::send`, to know whether a failed request ever left: for a launch
    // that is the difference between "nothing started" and "it may have".
    async fn request(
        &self,
        id: &str,
        runner: &Runner,
        method: &str,
        path: &str,
        body: Option<Value>,
        accept: &str,
    ) -> Result<String, Failure> {
        let mut spec: HttpSpec = serde_json::from_value(json!({
            "url": format!("{}/api/v2/{path}", runner.base_url())
        }))
        .expect("the url is the only key an HttpSpec needs");
        spec.tls = runner.tls.clone();
        let credentials =
            Credentials::resolve(self.secrets.as_ref(), Some(&runner.credential), &spec)
                .await
                // Where the secret should be goes to the log only: the error
                // may be shown to people who only see what the service does.
                .map_err(|e| {
                    warn!(runner = id, error = %e, "Runner credential not resolved");
                    Failure::NotSent("the runner's credential could not be read".to_string())
                })?;
        let has_token = credentials
            .item
            .as_ref()
            .is_some_and(|(_, f)| f.get("token").is_some_and(|t| !t.is_empty()));
        spec.auth = Some(if has_token { Auth::Bearer } else { Auth::Basic });
        let call = Call {
            item: id,
            spec: &spec,
            credentials: &credentials,
            timeout: TIMEOUT,
            retry: Retry::default(),
        };
        let payload = Payload {
            method: method.to_string(),
            body: body.map(|b| (b.to_string().into_bytes(), JSON.to_string())),
            headers: vec![("Accept".to_string(), accept.to_string())],
        };
        let http = self.http.as_ref();
        let request = self
            .engine
            .build(http, &call, &Scope::new(), &payload)
            .await
            .map_err(Failure::NotSent)?;
        let answer = http.send(request).await.map_err(|e| match e.retryable {
            true => Failure::Unclear(e.message),
            // The client could not even make the request (a CA file with no
            // certificate in it).
            false => Failure::NotSent(e.message),
        })?;
        if !(200..300).contains(&answer.status) {
            return Err(Failure::Answered(answer.status, describe(&answer)));
        }
        Ok(answer.body)
    }

    // The same for an answer in JSON; an empty one is null.
    async fn json(
        &self,
        id: &str,
        runner: &Runner,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Failure> {
        let text = self.request(id, runner, method, path, body, JSON).await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| {
            Failure::Unclear(
                "the answer is not JSON: is this the controller's address?".to_string(),
            )
        })
    }

    async fn get(&self, id: &str, runner: &Runner, path: &str) -> Result<Value, String> {
        self.json(id, runner, "GET", path, None)
            .await
            .map_err(Failure::text)
    }

    // The hosts or the groups of an inventory with exactly this name.
    async fn named(
        &self,
        id: &str,
        runner: &Runner,
        inventory: i64,
        kind: &str,
        name: &str,
    ) -> Result<Vec<Value>, String> {
        let path = format!(
            "inventories/{inventory}/{kind}/?{}",
            query(&[("name", name)])
        );
        let answer = self.get(id, runner, &path).await?;
        let results = answer["results"]
            .as_array()
            .ok_or_else(|| format!("the list of {kind} has no results"))?;
        // Only the exact name counts, whatever the filter of the controller
        // lets through: the limit of a job names one host, not a similar one.
        Ok(results
            .iter()
            .filter(|item| item["name"].as_str() == Some(name))
            .cloned()
            .collect())
    }
}

fn query(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

// A job template from the controller's answer. None: it has no id or no name.
fn template(value: &Value) -> Option<JobTemplate> {
    Some(JobTemplate {
        id: value["id"].as_i64()?,
        name: value["name"].as_str()?.to_string(),
        organization: value["summary_fields"]["organization"]["name"]
            .as_str()
            .map(str::to_string),
        inventory: value["inventory"].as_i64(),
        accepts_limit: value["ask_limit_on_launch"].as_bool().unwrap_or(false),
        accepts_variables: value["ask_variables_on_launch"].as_bool().unwrap_or(false),
    })
}

// The end of a text, at most this many bytes. A character that would be cut in
// two is left out whole.
fn end_of(mut text: String, last_bytes: usize) -> String {
    let mut start = text.len().saturating_sub(last_bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.split_off(start)
}

impl AutomationPort for Ascender {
    fn check<'a>(&'a self, id: &'a str, runner: &'a Runner) -> RunnerFuture<'a, ()> {
        Box::pin(async move { self.get(id, runner, "me/").await.map(|_| ()) })
    }

    // At most MAX_PAGES pages: a list that never ends must not keep the caller.
    fn templates<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        name: Option<&'a str>,
    ) -> RunnerFuture<'a, Vec<JobTemplate>> {
        Box::pin(async move {
            let size = PAGE_SIZE.to_string();
            let mut found = Vec::new();
            for page in 1..=MAX_PAGES {
                let page = page.to_string();
                let mut pairs = vec![("order_by", "name"), ("page_size", &size), ("page", &page)];
                if let Some(name) = name {
                    pairs.push(("name", name));
                }
                let answer = self
                    .get(id, runner, &format!("job_templates/?{}", query(&pairs)))
                    .await?;
                let results = answer["results"]
                    .as_array()
                    .ok_or("the list of job templates has no results")?;
                found.extend(results.iter().filter_map(template));
                if answer["next"].is_null() {
                    break;
                }
            }
            Ok(found)
        })
    }

    fn has_host<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        inventory: i64,
        host: &'a str,
    ) -> RunnerFuture<'a, bool> {
        Box::pin(async move {
            let hosts = self.named(id, runner, inventory, "hosts", host).await?;
            Ok(hosts.iter().any(|h| h["enabled"].as_bool().unwrap_or(true)))
        })
    }

    fn has_group<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        inventory: i64,
        name: &'a str,
    ) -> RunnerFuture<'a, bool> {
        Box::pin(async move {
            let groups = self.named(id, runner, inventory, "groups", name).await?;
            Ok(!groups.is_empty())
        })
    }

    fn launch<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        template: i64,
        limit: Option<&'a str>,
        extra_vars: &'a Map<String, Value>,
    ) -> LaunchFuture<'a> {
        Box::pin(async move {
            let mut body = json!({});
            if let Some(limit) = limit {
                // To the controller, an empty limit is no limit: every host.
                // Whoever gives one meant some host, and lost its name.
                if limit.trim().is_empty() {
                    return Err(LaunchError::Refused(
                        "the limit is empty, and the job would run on every host".to_string(),
                    ));
                }
                body["limit"] = json!(limit);
            }
            if !extra_vars.is_empty() {
                body["extra_vars"] = Value::Object(extra_vars.clone());
            }
            let path = format!("job_templates/{template}/launch/");
            let answer = self
                .json(id, runner, "POST", &path, Some(body))
                .await
                .map_err(|failure| match failure {
                    Failure::NotSent(e) => LaunchError::Refused(e),
                    // A 5xx can come from a proxy in front of a controller that
                    // did start the job. Any other status is its clear no.
                    Failure::Answered(status, e) if status < 500 => LaunchError::Refused(e),
                    Failure::Answered(_, e) | Failure::Unclear(e) => LaunchError::Unknown(e),
                })?;
            let job_id = answer["job"]
                .as_i64()
                .or_else(|| answer["id"].as_i64())
                .ok_or_else(|| LaunchError::Unknown("the answer names no job".to_string()))?;
            Ok(Launched {
                job_id,
                url: format!("{}/#/jobs/playbook/{job_id}/output", runner.base_url()),
                ignored: answer["ignored_fields"]
                    .as_object()
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default(),
            })
        })
    }

    fn job<'a>(&'a self, id: &'a str, runner: &'a Runner, job: i64) -> RunnerFuture<'a, JobState> {
        Box::pin(async move {
            let answer = self.get(id, runner, &format!("jobs/{job}/")).await?;
            let status = answer["status"]
                .as_str()
                .ok_or("the job has no status")?
                .to_string();
            Ok(JobState {
                finished: matches!(
                    status.as_str(),
                    "successful" | "failed" | "error" | "canceled"
                ),
                ok: status == "successful",
                status,
            })
        })
    }

    fn output<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        job: i64,
        last_bytes: usize,
    ) -> RunnerFuture<'a, String> {
        Box::pin(async move {
            let path = format!("jobs/{job}/stdout/?format=txt");
            let text = self
                .request(id, runner, "GET", &path, None, ANY)
                .await
                .map_err(Failure::text)?;
            // The end is what was asked for, and of an answer this long only
            // the start is here. Better none than one taken for the end.
            if text.len() >= KEPT {
                return Err("the output is too long to read its end (1 MiB or more)".to_string());
            }
            Ok(end_of(text, last_bytes))
        })
    }

    fn cancel<'a>(&'a self, id: &'a str, runner: &'a Runner, job: i64) -> RunnerFuture<'a, ()> {
        Box::pin(async move {
            self.json(id, runner, "POST", &format!("jobs/{job}/cancel/"), None)
                .await
                .map(|_| ())
                .map_err(Failure::text)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_text_never_cuts_a_character() {
        let end = |n| end_of("año".to_string(), n);
        assert_eq!(end(0), "");
        assert_eq!(end(1), "o");
        assert_eq!(end(2), "o", "half of the ñ is left out");
        assert_eq!(end(3), "ño");
        assert_eq!(end(100), "año");
    }
}
