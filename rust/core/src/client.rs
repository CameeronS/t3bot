use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use futures_util::future::{BoxFuture, FutureExt};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{io::AsyncWriteExt, process::Command};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Error, Result,
    brain_model::BrainModel,
    chat_image::ChatImage,
    connection::{Mode, T3Connection, unreadable},
    orders::ThreadRef,
    place,
    provider::{Capabilities, NewThread, Provider},
};

const TIMEOUT: Duration = Duration::from_secs(30);
const NAMES: &[&str] = if cfg!(windows) { &["t3.exe", "t3.cmd"] } else { &["t3"] };
/// Where Homebrew and others put commands. An app opened from the Finder doesn't have these on its PATH.
const FOLDERS: &[&str] = if cfg!(windows) { &[] } else { &["/opt/homebrew/bin", "/usr/local/bin"] };

/// A message T3 Code has accepted, and the turn that will answer it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub thread_id: String,
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Snapshot {
    pub thread: ThreadState,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadState {
    pub status: String,
    pub latest_run_id: Option<String>,
    pub title: Option<String>,
    pub archived: Option<bool>,
    /// When it was started, as T3 Code writes times.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Either "user" or "agent".
    #[serde(default)]
    pub created_by: Option<String>,
    pub pending_request_count: Option<i64>,
    pub pending_background_tasks: Option<Vec<serde::de::IgnoredAny>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub created_at: Option<String>,
    pub role: String,
    pub run_id: Option<String>,
    pub text: String,
}

/// Questions a thread is waiting for the user to answer, all in one request. Approvals aren't among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub request: String,
    pub asked: Vec<Asked>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    /// What the answer is filed under.
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<Choice>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Choice {
    pub label: String,
}

/// Drives T3 Code through its `t3` command, which already knows how to reach the running app.
/// Once the user has approved a direct connection, the calls every reply needs go that way instead.
#[derive(Debug, Clone)]
pub struct T3Client {
    executable: PathBuf,
    pub connection: Option<T3Connection>,
}

impl T3Client {
    /// Finds the `t3` command, or uses the one given.
    pub fn new(executable: Option<PathBuf>) -> Result<Self> {
        let own = [place::home().join(".t3").join("bin")];
        find_program(executable, "T3BOT_T3", NAMES, &own)
            .map(|executable| Self { executable, connection: None })
            .ok_or_else(|| Error::new("I can't find the t3 command. Install it from T3 Code, then reopen T3Bot."))
    }

    pub async fn add_project(&self, path: &str, title: &str) -> Result<()> {
        self.run(&["project", "add", path, "--title", title], None).await?;
        Ok(())
    }

    pub async fn start(&self, project: &str, title: &str, model: &BrainModel, message: &str) -> Result<Started> {
        let model = model.arguments();
        let mut args = vec!["thread", "start", project, "-", "--title", title];
        args.extend(model.iter().map(String::as_str));
        self.json(args, Some(message)).await
    }

    /// With `cutting_in`, whatever the agent was doing stops and it answers this instead. The `t3` command
    /// can't do that, so there the message waits its turn.
    pub async fn send(&self, thread: &str, message: &str, cutting_in: bool, images: &[ChatImage]) -> Result<Started> {
        let mode = if cutting_in { Mode::Restart } else { Mode::Queue };
        self.send_to(&ThreadRef { id: thread.into(), environment: None }, message, mode, images).await
    }

    /// The same, to a thread that may be on another machine.
    pub async fn send_to(&self, thread: &ThreadRef, message: &str, mode: Mode, images: &[ChatImage]) -> Result<Started> {
        if let Some(connection) = &self.connection {
            return connection.send(&thread.id, message, thread.environment.as_deref(), mode, images).await;
        }
        if thread.environment.is_some() {
            return Err(far_away());
        }
        if !images.is_empty() {
            return Err(Error::new("Connect to T3 Code in Settings to send images."));
        }
        self.json(vec!["thread", "send", &thread.id, "-"], Some(message)).await
    }

    /// Delivers the user's words to one of their threads. A busy agent sees them while it works.
    pub async fn tell(&self, thread: &ThreadRef, message: &str, images: &[ChatImage]) -> Result<()> {
        self.send_to(thread, message, Mode::Auto, images).await.map(drop)
    }

    pub async fn show(&self, thread: &ThreadRef, messages: usize) -> Result<Snapshot> {
        if let Some(connection) = &self.connection {
            return connection.show(&thread.id, messages, thread.environment.as_deref()).await;
        }
        if thread.environment.is_some() {
            return Err(far_away());
        }
        self.json(vec!["thread", "show", &thread.id, "--messages", &messages.to_string()], None).await
    }

    /// What the thread is waiting for the user to answer. Only the direct connection can tell.
    pub async fn questions(&self, thread: &ThreadRef) -> Result<Vec<Question>> {
        let Some(connection) = &self.connection else { return Ok(vec![]) };
        connection.questions(&thread.id, thread.environment.as_deref()).await
    }

    pub async fn configure(&self, thread: &str, model: &BrainModel) -> Result<()> {
        let model = model.arguments();
        let mut args = vec!["thread", "configure", thread];
        args.extend(model.iter().map(String::as_str));
        self.run(&args, None).await?;
        Ok(())
    }

    async fn json<T: DeserializeOwned>(&self, mut args: Vec<&str>, stdin: Option<&str>) -> Result<T> {
        args.push("--json");
        serde_json::from_slice(&self.run(&args, stdin).await?).map_err(unreadable)
    }

    /// What the command prints. It finishes even when the caller no longer waits, so nothing is left half sent.
    async fn run(&self, args: &[&str], stdin: Option<&str>) -> Result<Vec<u8>> {
        let mut command = Command::new(&self.executable);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let failed = |_| Error::new("I couldn't run the t3 command.");
        let mut child = command.spawn().map_err(failed)?;
        let (mut input, text) = (child.stdin.take(), stdin.unwrap_or_default().to_string());
        let write = async move {
            if let Some(input) = &mut input {
                _ = input.write_all(text.as_bytes()).await;
            }
        };
        // Read both outputs while writing, or a chatty command could fill a pipe and hang.
        let work = async { tokio::join!(write, child.wait_with_output()).1 };
        let done = tokio::spawn(tokio::time::timeout(TIMEOUT, work)).await;
        let Ok(Ok(output)) = done else {
            return Err(Error::no_answer("T3 Code took too long to answer."));
        };
        let output = output.map_err(failed)?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        let detail = [output.stderr, output.stdout].map(|text| String::from_utf8_lossy(&text).into_owned()).join("\n");
        let detail = detail.trim();
        let start = detail.grapheme_indices(true).rev().nth(299).map_or(0, |(at, _)| at);
        let said = format!("T3 Code said: {}", &detail[start..]);
        // The command gives no code, only words.
        let is_missing = detail.starts_with("Thread ") && detail.contains(" is no longer available.");
        Err(if is_missing { Error::MissingThread(said) } else { Error::Other(said) })
    }
}

/// What needs the direct connection can't be done without it.
impl Provider for T3Client {
    fn can(&self) -> Capabilities {
        let is_connected = self.connection.is_some();
        Capabilities {
            archives: is_connected,
            other_computers: is_connected,
            is_quick: is_connected,
            images: is_connected,
            asks_here: false,
        }
    }

    fn start<'a>(&'a self, new: NewThread<'a>) -> BoxFuture<'a, Result<Started>> {
        async move {
            let folder = new.folder.to_string_lossy();
            match self.start(&folder, new.title, new.model, new.message).await {
                Ok(started) => Ok(started),
                // The usual reason is that T3 Code doesn't know the folder yet.
                Err(_) => {
                    self.add_project(&folder, new.title).await?;
                    self.start(&folder, new.title, new.model, new.message).await
                }
            }
        }
        .boxed()
    }

    fn send<'a>(
        &'a self, thread: &'a ThreadRef, message: &'a str, mode: Mode, images: &'a [ChatImage],
    ) -> BoxFuture<'a, Result<Started>> {
        self.send_to(thread, message, mode, images).boxed()
    }

    fn show<'a>(&'a self, thread: &'a ThreadRef, messages: usize) -> BoxFuture<'a, Result<Snapshot>> {
        self.show(thread, messages).boxed()
    }

    fn questions<'a>(&'a self, thread: &'a ThreadRef) -> BoxFuture<'a, Result<Vec<Question>>> {
        self.questions(thread).boxed()
    }

    fn configure<'a>(&'a self, thread: &'a ThreadRef, model: &'a BrainModel) -> BoxFuture<'a, Result<()>> {
        self.configure(&thread.id, model).boxed()
    }

    fn archive<'a>(&'a self, thread: &'a ThreadRef, is_archived: bool) -> BoxFuture<'a, Result<()>> {
        async move {
            let connection = self.connection.as_ref().ok_or_else(far_away)?;
            connection.organize(&thread.id, if is_archived { "archive" } else { "unarchive" }).await
        }
        .boxed()
    }

    fn with_connection(&self, connection: Option<T3Connection>) -> Option<Arc<dyn Provider>> {
        Some(Self { connection, ..self.clone() }.into())
    }
}

impl From<T3Client> for Arc<dyn Provider> {
    fn from(client: T3Client) -> Self {
        Arc::new(client)
    }
}

fn far_away() -> Error {
    Error::new("I need the direct connection to reach other machines. Press Connect in settings.")
}

/// The program given, the one in `variable`, or the first with one of `names` in `own`, the usual folders or the PATH.
pub(crate) fn find_program(given: Option<PathBuf>, variable: &str, names: &[&str], own: &[PathBuf]) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let folders = (own.iter().cloned())
        .chain(FOLDERS.iter().map(PathBuf::from))
        .chain(env::split_paths(&path).filter(|folder| folder.is_absolute()));
    given
        .into_iter()
        .chain(env::var_os(variable).map(PathBuf::from))
        .chain(folders.flat_map(|folder| names.iter().map(move |name| folder.join(name))))
        .find(|file| is_executable(file))
}

#[cfg(unix)]
fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    file.metadata().is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(file: &Path) -> bool {
    file.is_file()
}
