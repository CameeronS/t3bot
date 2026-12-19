use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use unicode_segmentation::UnicodeSegmentation;
use url::Url;
use uuid::Uuid;

use crate::{
    Error, Result,
    chat_image::{ChatImage, MAX_COUNT},
    client::{Asked, Message, Question, Snapshot, Started, ThreadState},
    place::COMPUTER,
};

/// How a message reaches a thread that is busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// It waits its turn.
    Queue,
    /// Whatever the agent was doing stops.
    Restart,
    /// The agent sees it while it works.
    Auto,
}

/// How long T3 Code may stay silent during a tool call.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// The same for a bot's own calls, some of which wait for a thread.
#[cfg(feature = "direct")]
const PATIENT_TIMEOUT: Duration = Duration::from_secs(120);
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30);

const PROTOCOL: &str = "2025-06-18";

/// Where Swift ends a line. The last three are also allowed inside JSON text, where they get lost.
const LINE_ENDS: [char; 7] = ['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];

#[derive(Deserialize)]
struct Reply {
    result: Option<Value>,
    error: Option<Failure>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    structured_content: Option<Value>,
    content: Option<Vec<Content>>,
    is_error: Option<bool>,
}

#[derive(Deserialize)]
struct Content {
    text: Option<String>,
}

#[derive(Deserialize)]
struct Failure {
    message: String,
}

/// A tool's failure comes as JSON in its text, with a code saying what kind it is.
#[derive(Deserialize)]
struct ToolFailure {
    code: String,
    message: String,
}

/// Why a request got no reply.
#[derive(Clone)]
enum Fault {
    SessionEnded,
    Failed(Error),
}

type Attempt<T> = std::result::Result<T, Fault>;

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        Fault::Failed(error)
    }
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::SessionEnded => Error::no_answer("T3 Code ended the connection. Try again."),
            Fault::Failed(error) => error,
        }
    }
}

/// A direct line to T3 Code's MCP server, for when launching the `t3` command is too slow.
/// Copies share one session.
#[derive(Clone)]
pub struct T3Connection {
    line: Arc<Line>,
}

struct Line {
    endpoint: Url,
    token: String,
    http: reqwest::Client,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: Option<String>,
    opening: Option<Shared<BoxFuture<'static, Attempt<Option<String>>>>>,
    last_id: u64,
}

/// Leaves out the token.
impl fmt::Debug for T3Connection {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("T3Connection").field("endpoint", &self.line.endpoint.as_str()).finish_non_exhaustive()
    }
}

impl T3Connection {
    pub fn new(origin: &Url, token: &str) -> Self {
        let endpoint = origin.join("mcp").expect("T3 Code has a web address");
        let line = Line { endpoint, token: token.into(), http: http(), state: Mutex::default() };
        Self { line: Arc::new(line) }
    }

    /// Calls one of T3 Code's tools. `arguments` is a JSON object.
    pub async fn call<T: DeserializeOwned>(&self, tool: &str, arguments: Value) -> Result<T> {
        let params = json!({"name": tool, "arguments": arguments});
        let result = self.request("tools/call", &params, TIMEOUT).await?;
        let outcome: Option<Outcome> = result.map(serde_json::from_value).transpose().map_err(unreadable)?;
        let mut text = None;
        if let Some(outcome) = outcome {
            // An error may have structured content of its own. Show the explanation T3 Code
            // supplied instead of trying to interpret it as a successful send.
            if let Some(value) = outcome.structured_content.filter(|_| outcome.is_error != Some(true)) {
                return serde_json::from_value(value).map_err(unreadable);
            }
            text = outcome.content.and_then(|content| content.into_iter().next()?.text);
        }
        let failure = text.as_deref().and_then(|text| serde_json::from_str::<ToolFailure>(text).ok());
        let said = failure.as_ref().map(|failure| &failure.message).or(text.as_ref());
        let said = said.map_or("nothing useful.".into(), |said| said.graphemes(true).take(300).collect::<String>());
        let said = format!("T3 Code said: {said}");
        Err(match failure {
            Some(failure) if failure.code == "thread_not_found" => Error::MissingThread(said),
            _ => Error::Other(said),
        })
    }

    /// Everything T3 Code offers T3Bot, as MCP's `tools/list` has it.
    #[cfg(feature = "direct")]
    pub async fn tools(&self) -> Result<Vec<Value>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            tools: Vec<Value>,
            next_cursor: Option<String>,
        }
        let (mut all, mut params) = (vec![], json!({}));
        loop {
            let page = self.request("tools/list", &params, TIMEOUT).await?.unwrap_or_default();
            let page: Page = serde_json::from_value(page).map_err(unreadable)?;
            all.extend(page.tools);
            let Some(cursor) = page.next_cursor else { return Ok(all) };
            params = json!({"cursor": cursor});
        }
    }

    /// Passes on a bot's own call and T3 Code's answer, both unchanged.
    #[cfg(feature = "direct")]
    pub async fn relay(&self, tool: &str, arguments: Value) -> Result<Value> {
        let params = json!({"name": tool, "arguments": arguments});
        Ok(self.request("tools/call", &params, PATIENT_TIMEOUT).await?.unwrap_or_default())
    }

    async fn request(&self, method: &str, params: &Value, timeout: Duration) -> Result<Option<Value>> {
        let body = match self.attempt(method, params, timeout).await {
            Err(Fault::SessionEnded) => {
                // T3 Code restarted, so introduce ourselves again.
                self.state().session = None;
                self.attempt(method, params, timeout).await?
            }
            other => other?,
        };
        let reply: Reply = serde_json::from_str(&body).map_err(unreadable)?;
        match reply.error {
            Some(error) => Err(Error::new(format!("T3 Code said: {}", error.message))),
            None => Ok(reply.result),
        }
    }

    async fn attempt(&self, method: &str, params: &Value, timeout: Duration) -> Attempt<String> {
        let session = self.session().await?;
        Ok(self.post(method, Some(params), timeout, session.as_deref()).await?.0)
    }

    // MARK: Protocol

    /// Several calls may arrive before the first one has connected. They share one session, and it
    /// opens even if the call that asked for it is given up.
    async fn session(&self) -> Attempt<Option<String>> {
        let opening = {
            let mut state = self.state();
            if state.session.is_some() {
                return Ok(state.session.clone());
            }
            let open = || {
                let connection = self.clone();
                let task = tokio::spawn(async move {
                    let opened = connection.open().await;
                    let mut state = connection.state();
                    state.opening = None;
                    if let Ok(session) = &opened {
                        state.session.clone_from(session);
                    }
                    opened
                });
                task.map(|done| done.unwrap_or(Err(Fault::SessionEnded))).boxed().shared()
            };
            state.opening.get_or_insert_with(open).clone()
        };
        opening.await
    }

    async fn open(&self) -> Attempt<Option<String>> {
        let hello = json!({
            "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "T3Bot", "version": "0.3.0"},
        });
        let (_, session) = self.post("initialize", Some(&hello), OPEN_TIMEOUT, None).await?;
        self.post("notifications/initialized", None, OPEN_TIMEOUT, session.as_deref()).await?;
        Ok(session)
    }

    /// The body of the reply, and the session if the server named one.
    async fn post(
        &self, method: &str, params: Option<&Value>, timeout: Duration, session: Option<&str>,
    ) -> Attempt<(String, Option<String>)> {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if let Some(params) = params {
            message["params"] = params.clone();
        }
        let is_notification = method.starts_with("notifications/");
        if !is_notification {
            let mut state = self.state();
            state.last_id += 1;
            message["id"] = state.last_id.into();
        }

        let mut request = self.line.http.post(self.line.endpoint.clone()).bearer_auth(&self.line.token).json(&message);
        request = request.header("Accept", "application/json, text/event-stream");
        if method != "initialize" {
            request = request.header("MCP-Protocol-Version", PROTOCOL);
        }
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }

        let mut response = within(timeout, request.send()).await?;
        match response.status().as_u16() {
            200..300 => {}
            401 => return Err(Error::SignedOut.into()),
            400 | 404 => return Err(Fault::SessionEnded),
            status => return Err(Error::new(format!("T3 Code answered with error {status}.")).into()),
        }
        let header = |name| response.headers().get(name).and_then(|value| value.to_str().ok());
        let new_session = header("Mcp-Session-Id").map(String::from);
        if is_notification {
            return Ok((String::new(), new_session));
        }

        // A reply is either plain JSON or a stream of events that may carry progress first.
        let is_stream = header("Content-Type").is_some_and(|kind| kind.contains("event-stream"));
        let (mut body, mut unread) = (String::new(), Vec::new());
        loop {
            let chunk = within(timeout, response.chunk()).await?;
            unread.extend_from_slice(chunk.as_deref().unwrap_or(b"\n"));
            let whole = unread.iter().rposition(|byte| matches!(byte, b'\n' | b'\r')).map_or(0, |end| end + 1);
            let lines: Vec<u8> = unread.drain(..whole).collect();
            for line in String::from_utf8_lossy(&lines).split(LINE_ENDS) {
                if !is_stream {
                    body += line;
                } else if let Some(event) = line.strip_prefix("data:") {
                    let fields: Value = serde_json::from_str(event).unwrap_or_default();
                    if fields.get("result").or(fields.get("error")).is_some() {
                        return Ok((event.into(), new_session));
                    }
                }
            }
            if chunk.is_none() {
                return Ok((body, new_session));
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.line.state.lock().unwrap()
    }
}

#[derive(Deserialize)]
struct ReadResult {
    thread: ThreadState,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    #[serde(alias = "timestamp")]
    created_at: Option<String>,
    r#type: String,
    run_id: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Upload {
    attachment_id: String,
    relative_url: String,
}

/// Uploads that no message carries yet. Only those can be discarded, and they are when this is dropped,
/// so a caller that stops waiting still releases them.
struct Pending {
    connection: T3Connection,
    ids: Vec<String>,
    runtime: Handle,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.ids.is_empty() {
            return;
        }
        let (connection, ids) = (self.connection.clone(), std::mem::take(&mut self.ids));
        self.runtime.spawn(async move {
            for id in ids {
                _ = connection.call::<IgnoredAny>("t3_attachment_discard", json!({"attachmentId": id})).await;
            }
        });
    }
}

impl T3Connection {
    pub async fn send(
        &self, thread: &str, message: &str, environment: Option<&str>, mode: Mode, images: &[ChatImage],
    ) -> Result<Started> {
        if !images.is_empty() {
            if environment.is_some() {
                return Err(Error::new(format!("T3 Code can only send images to threads on this {COMPUTER}.")));
            }
            return self.send_images(images, thread, message).await;
        }
        let arguments = json!({"threadId": thread, "message": message, "mode": mode});
        self.call("t3_thread_send", place(environment, arguments)).await
    }

    /// Upload first, then submit the whole turn in one call. The upload URL is already signed.
    async fn send_images(&self, images: &[ChatImage], thread: &str, message: &str) -> Result<Started> {
        if images.len() > MAX_COUNT {
            return Err(Error::new(format!("Attach up to {MAX_COUNT} images at once.")));
        }
        let mut pending = Pending { connection: self.clone(), ids: vec![], runtime: Handle::current() };
        let mut attachments = vec![];
        for image in images {
            let mut item =
                json!({"type": "image", "name": image.name, "mimeType": image.mime_type, "sizeBytes": image.data.len()});
            let upload: Upload = self.call("t3_attachment_prepare_upload", json!({"upload": item})).await?;
            pending.ids.push(upload.attachment_id.clone());
            let endpoint = &self.line.endpoint;
            let url = endpoint.join(&upload.relative_url).ok().filter(|url| url.origin() == endpoint.origin());
            let url = url.ok_or_else(|| Error::new("T3 Code returned an invalid upload address."))?;
            let request = self.line.http.post(url).header("Content-Type", image.mime_type).body(image.data.to_vec());
            let sent = async {
                let response = request.send().await?;
                let status = response.status();
                response.bytes().await.map(|_| status)
            };
            if !within(UPLOAD_TIMEOUT, sent).await?.is_success() {
                return Err(Error::new(format!("T3 Code couldn’t upload {}.", image.name)));
            }
            item["id"] = upload.attachment_id.into();
            attachments.push(item);
        }
        let arguments = json!({
            "threadId": thread, "message": message, "attachments": attachments,
            "clientRequestId": Uuid::new_v4().to_string().to_uppercase(),
        });
        let started = self.call("t3_thread_send_attachments", arguments).await?;
        pending.ids.clear();
        Ok(started)
    }

    /// `archive` or `unarchive`, among others.
    /// Only for threads on this computer: another computer looks after its own.
    pub async fn organize(&self, thread: &str, action: &str) -> Result<()> {
        self.call::<IgnoredAny>("t3_thread_organize", json!({"threadId": thread, "action": action})).await?;
        Ok(())
    }

    pub async fn show(&self, thread: &str, messages: usize, environment: Option<&str>) -> Result<Snapshot> {
        let arguments = json!({"threadId": thread, "limit": messages, "runLimit": 1, "maxCharsPerItem": 20_000});
        let read: ReadResult = self.call("t3_thread_read", place(environment, arguments)).await?;
        let messages = read.items.into_iter().filter_map(|item| {
            let role = match item.r#type.as_str() {
                "user_message" => "user",
                "assistant_message" => "assistant",
                _ => return None,
            };
            Some(Message {
                created_at: item.created_at,
                role: role.into(),
                run_id: item.run_id,
                text: item.text.unwrap_or_default(),
            })
        });
        Ok(Snapshot { thread: read.thread, messages: messages.collect() })
    }

    pub async fn questions(&self, thread: &str, environment: Option<&str>) -> Result<Vec<Question>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Listed {
            request_ids: Vec<String>,
        }
        #[derive(Deserialize)]
        struct Read {
            questions: Vec<Asked>,
        }
        let ask = |arguments: Value| place(environment, arguments);
        let listed: Listed = self.call("t3_pending_request", ask(json!({"action": "list", "threadId": thread}))).await?;
        let mut all = vec![];
        for request in listed.request_ids {
            let arguments = ask(json!({"action": "read", "threadId": thread, "requestId": request}));
            let read: Read = self.call("t3_pending_request", arguments).await?;
            all.push(Question { request, asked: read.questions });
        }
        Ok(all)
    }
}

/// The same call for another machine, when there is one.
pub(crate) fn place(environment: Option<&str>, mut arguments: Value) -> Value {
    if let Some(environment) = environment {
        arguments["environmentId"] = environment.into();
    }
    arguments
}

/// T3 Code is on this computer, so a proxy would only get in the way.
pub(crate) fn http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().expect("a plain HTTP client always builds")
}

/// Waits for one step of an exchange with T3 Code, and puts a failure to reach it in plain words.
pub(crate) async fn within<T>(limit: Duration, step: impl Future<Output = reqwest::Result<T>>) -> Result<T> {
    match tokio::time::timeout(limit, step).await {
        Ok(done) => done.map_err(|_| Error::no_answer("I couldn't reach T3 Code. Is it open?")),
        Err(_) => Err(Error::no_answer("T3 Code took too long to answer.")),
    }
}

pub(crate) fn unreadable(_: serde_json::Error) -> Error {
    Error::no_answer("T3 Code gave an answer I couldn't read.")
}
