//! The bots and their conversations, as one thing the screens can watch and talk to.
//!
//! One thread of its own does all of it. Between two awaits nothing else runs there, and much of the code
//! leans on that.

mod answering;
mod bots;
#[cfg(feature = "direct")]
mod direct;
mod draft;
mod icon;
mod listening;
mod mouth;
mod ordering;
mod senses;
mod settings;
mod shortcut;
mod sync;
// They need a stand-in for the `t3` command, which is a shell script.
#[cfg(all(test, unix))]
mod tests;

use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    collections::{BTreeMap, HashMap},
    mem,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use futures_util::FutureExt;
use jiff::Timestamp;
use serde_json::Value;
use t3bot_core::{
    Error, Result,
    brain::{self, Brain, Heard, Interruption},
    brain_model::BrainModel,
    chat_image::ChatImage,
    client::T3Client,
    connection::T3Connection,
    deletion::Deletion,
    label::{self, Label},
    orders::ThreadRef,
    overview::{Contact, Overview},
    pending::Pending,
    place::{self, COMPUTER},
    provider::Provider,
    roster::{FIRST_ID, ORIGINAL_NAME, Profile, Roster},
    sign_in::{self, T3Credential},
    sync::{Conversation, Ledger},
    voices,
    watcher::{News, Watcher},
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::{AbortHandle, LocalSet, spawn_local},
    time::sleep,
};
use uuid::Uuid;

#[cfg(debug_assertions)]
pub use self::icon::make_app_icons;
pub(crate) use self::settings::write_whole;
pub use self::shortcut::joined;
use self::{bots::tidy, listening::Microphone, mouth::Mouth, ordering::Undelivered, senses::Senses, settings::Settings};
use crate::{
    view::{Act, Alerts, Attention, Draft, Line, Model, Phase, Picture, View},
    voice::{Ears, Progress},
};

const DEFAULT_VOICE: &str = "Harper";
const NOT_READY: &str = "I'm still getting ready.";
const NO_MICROPHONE: &str = "I'm not allowed to use the microphone.";

/// The shortest time between two views. The last change always gets there.
const FRAME: Duration = Duration::from_millis(33);

/// Something for the windows to react to.
#[derive(Debug, Clone)]
pub enum Change {
    /// What the screens should show from now on.
    View(Box<View>),
    /// How loud the microphone is, from 0 to 1, about ten times a second while it's open. None once it's closed.
    Level(Option<f32>),
    /// The user's words came through, and the answer may take a moment.
    Heard,
    /// A page to open in the user's browser.
    Open(String),
    /// Something the user was doing elsewhere is done, so the chat comes to the front.
    Front,
    #[cfg(feature = "direct")]
    Quit,
    /// A bot has something new while the user is away.
    Alert,
}

pub enum Attachment {
    File(PathBuf),
    Pasted { name: String, data: Vec<u8> },
}

/// The same bots however often it's cloned. Nothing here waits, so it's safe to call from any window.
#[derive(Clone)]
pub struct Bot {
    shown: Arc<Shown>,
    jobs: mpsc::UnboundedSender<Job>,
}

/// Something to do on the bots' own thread.
type Job = Box<dyn FnOnce(&Rc<Bots>) + Send>;

/// What any thread may look at.
struct Shown {
    view: Mutex<View>,
    /// The pictures in the messages and drafts, by id.
    images: Mutex<HashMap<String, ChatImage>>,
    /// The chosen icons by bot. A bot without one wears its own face.
    icons: Mutex<HashMap<String, Arc<[u8]>>>,
}

/// Where everything is. Tests have a place of their own.
struct Setup {
    support: PathBuf,
    home: PathBuf,
    t3_home: PathBuf,
    /// The `t3` command, or none to look for it.
    t3: Option<PathBuf>,
    #[cfg(feature = "direct")]
    /// The same for `claude`.
    claude: Option<PathBuf>,
    #[cfg(feature = "direct")]
    /// The same for `codex`.
    codex: Option<PathBuf>,
    connect: fn(&Setup, &T3Credential) -> Option<T3Connection>,
    senses: Senses,
    hotkey: Hotkey,
    /// How long a second is. Tests don't have five minutes.
    second: Duration,
    /// How often to look at the other computers while nothing changes here.
    sync_every: Duration,
}

/// Has the system tell the app about these keys from now on and no others, and returns whether it will.
pub type Hotkey = Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>;

impl Setup {
    fn settings(&self) -> PathBuf {
        self.support.join("settings.json")
    }

    fn sign_in(&self) -> PathBuf {
        self.support.join("t3-code-sign-in.json")
    }

    /// What the voice and the ears need, downloaded once.
    fn models(&self) -> PathBuf {
        self.support.join("models")
    }

    /// Where a bot thinks and keeps its files.
    fn folder(&self, bot: &str) -> PathBuf {
        if bot == FIRST_ID { self.support.join("brain") } else { self.support.join("bots").join(bot) }
    }

    fn icon(&self, bot: &str) -> PathBuf {
        self.support.join(if bot == FIRST_ID { "icon.png".into() } else { format!("icon-{bot}.png") })
    }
}

impl Bot {
    /// Wakes the bots up. `tell` hears of every change, from any thread.
    pub fn start(
        hotkey: Hotkey, tell: impl Fn(Change) + Send + Sync + 'static, elevenlabs: Arc<crate::elevenlabs::ElevenLabs>,
    ) -> Self {
        let setup = Setup {
            support: place::support(),
            home: place::home(),
            t3_home: place::t3_home(),
            t3: None,
            #[cfg(feature = "direct")]
            claude: None,
            #[cfg(feature = "direct")]
            codex: None,
            connect: |_, credential| credential.connection(),
            senses: Senses { elevenlabs: Some(elevenlabs), ..Senses::real() },
            hotkey,
            second: Duration::from_secs(1),
            sync_every: sync::EVERY,
        };
        #[cfg(target_os = "macos")]
        Settings::take_over(&setup.settings(), || crate::swift::Saved::read(crate::swift::DOMAIN));
        Self::open(setup, tell)
    }

    fn open(setup: Setup, tell: impl Fn(Change) + Send + 'static) -> Self {
        let saved = Settings::load(&setup.settings());
        let first = || Roster::new(Profile { id: FIRST_ID.into(), ..Profile::new(ORIGINAL_NAME, DEFAULT_VOICE) });
        let mut view = View::new(saved.bots.unwrap_or_else(first));
        let keys = saved.shortcut.and_then(|keys| Some((shortcut::labels(&keys)?, keys)));
        let (labels, shortcut) = keys.unwrap_or_else(|| (view.shortcut.clone(), shortcut::STANDARD.into()));
        view.shortcut = labels;
        view.pause = saved.pause.unwrap_or_default();
        view.speed = saved.speed.unwrap_or_default();
        view.speaks_up = saved.speaks_up.unwrap_or(true);
        view.shows_in_tray = saved.shows_in_tray.unwrap_or(true);
        view.theme = saved.theme.unwrap_or_default();
        view.keeps_ready = saved.keeps_ready.unwrap_or(true);
        view.alerts = saved.alerts.unwrap_or_default();
        view.remember(saved.attention.unwrap_or_default());
        let mut icons = HashMap::new();
        for bot in view.roster.bots() {
            if let Ok(icon) = std::fs::read(setup.icon(&bot.id)) {
                view.icons.push((bot.id.clone(), icon::mark(&icon).into()));
                icons.insert(bot.id.clone(), icon.into());
            }
        }

        let (jobs, mut inbox) = mpsc::unbounded_channel::<Job>();
        let bot = Self { shown: Arc::new(Shown::new(view.clone(), icons)), jobs };
        let (shown, later) = (bot.shown.clone(), bot.jobs.downgrade());
        let work = move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let ledger = saved.sync.unwrap_or_default();
            let labels = saved.labels.unwrap_or_default();
            #[cfg_attr(not(feature = "direct"), expect(unused_mut))]
            let mut state = State { shortcut, watches: saved.watches, labels, group: saved.group, ledger, ..State::new(view) };
            #[cfg(feature = "direct")]
            state.restore(saved.direct.unwrap_or_default());
            let bots = Rc::new(Bots {
                microphone: Microphone::new(setup.senses.line.clone()),
                setup,
                tell: Box::new(tell),
                shown,
                later,
                changed: Notify::new(),
                sync_wanted: Notify::new(),
                state: RefCell::new(state),
                shelf: Default::default(),
                keys: Default::default(),
            });
            LocalSet::new().block_on(&runtime, async move {
                let publisher = bots.clone();
                spawn_local(async move {
                    while AssertUnwindSafe(publisher.publish()).catch_unwind().await.is_err() {
                        publisher.break_down();
                        sleep(FRAME).await;
                    }
                });
                bots.load();
                while let Some(job) = inbox.recv().await {
                    if catch_unwind(AssertUnwindSafe(|| job(&bots))).is_err() {
                        bots.break_down();
                    }
                }
            });
        };
        thread::Builder::new().name("bots".into()).spawn(work).expect("a thread for the bots");
        bot
    }

    /// Only shows this, for trying out the screens.
    #[cfg(debug_assertions)]
    pub fn showing(view: View) -> Self {
        Self { shown: Arc::new(Shown::new(view, HashMap::new())), jobs: mpsc::unbounded_channel().0 }
    }

    pub fn view(&self) -> View {
        self.shown.view.lock().unwrap().clone()
    }

    pub fn act(&self, act: Act) {
        self.run(move |bots| bots.act(act));
    }

    /// Ends the bots' programs and then the app.
    #[cfg(feature = "direct")]
    pub fn quit(&self) {
        self.run(|bots| bots.quit());
    }

    pub fn attach(&self, files: Vec<Attachment>) {
        self.run(move |bots| bots.attach(files));
    }

    pub fn choose_icon(&self, bot: String, file: PathBuf) {
        self.run(move |bots| bots.choose_icon(bot, file));
    }

    /// A picture in a message or a draft, and its type.
    pub fn image(&self, id: &str) -> Option<(&'static str, Arc<[u8]>)> {
        self.shown.images.lock().unwrap().get(id).map(|image| (image.mime_type, image.data.clone()))
    }

    /// A bot's own icon, as a PNG.
    pub fn icon(&self, id: &str) -> Option<Arc<[u8]>> {
        self.shown.icons.lock().unwrap().get(id).cloned()
    }

    /// The custom picture or built-in face for the Dock or taskbar, as a PNG.
    pub fn app_icon(&self, bot: &Profile) -> Option<Arc<[u8]>> {
        self.icon(&bot.id).or_else(|| icon::face(bot))
    }

    fn run(&self, job: impl FnOnce(&Rc<Bots>) + Send + 'static) {
        _ = self.jobs.send(Box::new(job));
    }
}

impl Shown {
    fn new(view: View, icons: HashMap<String, Arc<[u8]>>) -> Self {
        Self { view: Mutex::new(view), images: Mutex::default(), icons: Mutex::new(icons) }
    }
}

/// What a bot said to another, until the one who asked can tell the user.
struct Answer {
    to: String,
    from: String,
    text: String,
    heard: Heard,
    aloud: bool,
}

/// What the bot is doing for the user right now.
#[derive(Clone)]
struct Turn {
    task: AbortHandle,
    is_stopped: Rc<Cell<bool>>,
}

struct State {
    /// What the screens show. The draft in it is the current bot's.
    view: View,
    /// The other bots' unsent messages, and the threads they're for.
    drafts: HashMap<String, (Draft, Option<Contact>)>,
    shortcut: String,
    watches: Option<Value>,
    /// The last threads bots started, the newest at the end.
    labels: Vec<Label>,
    group: Option<String>,
    client: Option<T3Client>,
    #[cfg(feature = "direct")]
    direct: Option<Arc<t3bot_core::direct::threads::Direct>>,
    #[cfg(feature = "direct")]
    parked: direct::Parked,
    models: Vec<BrainModel>,
    /// The bots that have been talked to since the app started.
    brains: HashMap<String, Brain>,
    /// The current bot's, once the app has started.
    brain: Option<Brain>,
    /// Or why there's none. The same goes for the mouth.
    ears: Result<Arc<dyn Ears>>,
    mouth: Result<Rc<Mouth>>,
    looks: HashMap<String, String>,
    filed_until: Timestamp,
    /// The bot the user asked for, once the current one is done talking.
    put_through: Option<String>,
    overview: Option<Overview>,
    /// Along with the brain that looks at the threads for it.
    watcher: Option<(Watcher, Brain)>,
    news: Pending<News>,
    answers: Pending<Answer>,
    /// Messages between bots since the user last spoke. Without a limit they could chat forever.
    exchanges: usize,
    /// Held while a bot hears something from another one.
    hearing: HashMap<String, Rc<tokio::sync::Mutex<()>>>,
    /// What the bots are on all the user's computers, as far as this one knows.
    ledger: Ledger,
    keeps_in_sync: bool,
    /// The copies of icons the other computers get, by picture.
    small_pictures: HashMap<String, Vec<u8>>,
    /// What the other computers were last told, to tell it only once.
    told: Option<String>,
    /// The threads of the bots this computer is home to, as last seen, so the others hear when one changes.
    conversations: BTreeMap<String, Conversation>,
    undelivered: Vec<Undelivered>,
    /// How often each bot started over, so what arrives late from an old conversation isn't told to the new one.
    restarts: HashMap<String, usize>,
    /// A bot gets one go at mending an order by itself each time the user asks for something, so it can't go
    /// round in circles. After that it hears what failed along with the user's next words.
    has_retried: bool,
    /// What the app has asked the user to say yes to.
    deletion: Option<Deletion>,
    waiting_for_answer: Option<AbortHandle>,
    turn: Option<Turn>,
    /// Listens for as long as a call goes on, alongside every reply.
    call: Option<AbortHandle>,
    interruption: Option<Interruption>,
    /// When the user last picked whom they talk to.
    last_passed_on: Timestamp,
    last_line: u64,
    /// The last line that the user said rather than typed.
    spoken: Option<u64>,
}

impl State {
    fn new(view: View) -> Self {
        Self {
            view,
            drafts: HashMap::new(),
            shortcut: String::new(),
            watches: None,
            labels: vec![],
            group: None,
            client: None,
            #[cfg(feature = "direct")]
            direct: None,
            #[cfg(feature = "direct")]
            parked: Default::default(),
            models: vec![],
            brains: HashMap::new(),
            brain: None,
            ears: Err(Error::new(NOT_READY)),
            mouth: Err(Error::new(NOT_READY)),
            looks: HashMap::new(),
            filed_until: Timestamp::MIN,
            put_through: None,
            overview: None,
            watcher: None,
            news: Pending::default(),
            answers: Pending::default(),
            exchanges: 0,
            hearing: HashMap::new(),
            ledger: Ledger::default(),
            keeps_in_sync: false,
            small_pictures: HashMap::new(),
            told: None,
            conversations: BTreeMap::new(),
            undelivered: vec![],
            restarts: HashMap::new(),
            has_retried: false,
            deletion: None,
            waiting_for_answer: None,
            turn: None,
            call: None,
            interruption: None,
            last_passed_on: Timestamp::MIN,
            last_line: 0,
            spoken: None,
        }
    }

    fn current(&self) -> &str {
        &self.view.roster.current().id
    }

    fn connection(&self) -> Option<T3Connection> {
        self.client.as_ref()?.connection.clone()
    }

    /// Whether the bots' own conversations run outside T3 Code, and so on this computer only.
    fn is_direct(&self) -> bool {
        #[cfg(feature = "direct")]
        return self.view.agents.runner != crate::view::Runner::T3Code;
        #[cfg(not(feature = "direct"))]
        false
    }

    /// What runs the bots' threads, once the app has found it.
    fn provider(&self) -> Option<Arc<dyn Provider>> {
        #[cfg(feature = "direct")]
        if self.is_direct() {
            return Some(self.direct.clone()?);
        }
        Some(self.client.clone()?.into())
    }

    fn draft_of(&mut self, bot: &str) -> Option<&mut Draft> {
        if bot == self.current() { Some(&mut self.view.draft) } else { self.drafts.get_mut(bot).map(|(draft, _)| draft) }
    }

    fn all_drafts(&mut self) -> impl Iterator<Item = &mut Draft> {
        self.drafts.values_mut().map(|(draft, _)| draft).chain([&mut self.view.draft])
    }

    /// Returns the new line's id.
    fn add_line(&mut self, kind: brain::Kind, text: &str, images: Vec<Picture>) -> u64 {
        self.last_line += 1;
        let (id, image_count) = (self.last_line, images.len());
        self.view.lines.push(Line {
            created_at: Some(Timestamp::now().to_string()),
            id,
            kind,
            text: text.into(),
            images,
            image_count,
        });
        id
    }

    /// Every name a label can have. A label stays the same when its bot gets another name or is deleted.
    fn labels_known(&self) -> Vec<&str> {
        let names = self.view.roster.bots().iter().map(|bot| &bot.name);
        names.chain(self.labels.iter().map(|label| &label.bot)).map(String::as_str).collect()
    }

    /// The threads the user could talk to, called what they're called without the label of the bot that started them.
    fn contacts(&self, overview: &Overview) -> Vec<Contact> {
        let bots = self.labels_known();
        let name = |contact: Contact| Contact { name: label::take_off(&contact.name, &bots), ..contact };
        overview.contacts().into_iter().map(name).collect()
    }

    /// The threads that lost their label, or have another bot's, as far as the overview knows.
    fn unlabelled(&self, overview: &Overview) -> Vec<Label> {
        let (bots, threads) = (self.labels_known(), overview.contacts());
        let is_off = |label: &&Label| {
            let title = threads.iter().find(|it| it.thread == label.thread).map(|it| &it.name);
            title.is_some_and(|title| label::put_on(title, &label.bot, &bots) != *title)
        };
        self.labels.iter().filter(is_off).cloned().collect()
    }

    fn choose_model(&mut self, id: String) {
        let shown = self.models.iter().filter(|model| !model.is_legacy || model.id() == id);
        self.view.models =
            shown.map(|it| Model { id: it.id(), name: it.name.clone(), provider: it.provider_name.clone() }).collect();
        self.view.model = id;
    }

    fn model_for(&self, bot: &Profile) -> Option<&BrainModel> {
        BrainModel::preferred(&self.models, bot.model.as_deref())
    }

    /// Has the mouth sound like the current bot from the next sentence on.
    fn tune(&self) {
        if let Ok(mouth) = &self.mouth {
            let bot = self.view.roster.current();
            mouth.set_voice(&bot.voice);
            mouth.set_speed(self.view.speed_of(bot));
        }
    }
}

/// Everything behind a `Bot`, on its own thread.
struct Bots {
    setup: Setup,
    tell: Box<dyn Fn(Change)>,
    shown: Arc<Shown>,
    /// Does something here from another thread. It's weak, so the thread ends along with the last `Bot`.
    later: mpsc::WeakUnboundedSender<Job>,
    changed: Notify,
    /// Something changed that the other computers should hear about.
    sync_wanted: Notify,
    state: RefCell<State>,
    microphone: Microphone,
    /// Held while changing how the bots look in T3 Code, so that happens one change after the other.
    shelf: tokio::sync::Mutex<()>,
    /// The same for changing the hotkey.
    keys: tokio::sync::Mutex<()>,
}

/// Runs heavy work without holding up anything else.
async fn elsewhere<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|stopped| resume_unwind(stopped.into_panic()))
}

impl Bots {
    /// For looking. Never keep this, or what `change` gives, across an await.
    fn now(&self) -> Ref<'_, State> {
        self.state.borrow()
    }

    /// For changing something, which the screens then hear about.
    fn change(&self) -> RefMut<'_, State> {
        self.changed.notify_one();
        self.state.borrow_mut()
    }

    /// Marks a bot as having this for the user, and catches their eye when it's new and alerts are on.
    fn notice(&self, bot: &str, what: Attention) {
        let (is_new, alerts) = {
            let view = &mut self.change().view;
            (view.notice(bot, what), view.alerts)
        };
        if !is_new {
            return;
        }
        // It stays until they open the bot, even across a restart.
        self.save();
        if alerts == Alerts::On {
            (self.tell)(Change::Alert);
        }
    }

    async fn publish(&self) {
        loop {
            self.changed.notified().await;
            let view = {
                let state = self.now();
                let drafts = state.drafts.values().map(|(draft, _)| draft).chain([&state.view.draft]);
                let glanced = state.view.glance.iter().flat_map(|glance| &glance.lines).flatten();
                let pictures =
                    state.view.lines.iter().chain(glanced).map(|line| &line.images).chain(drafts.map(|draft| &draft.images));
                let used: Vec<_> = pictures.flatten().map(|picture| picture.id.as_str()).collect();
                self.shown.images.lock().unwrap().retain(|id, _| used.contains(&id.as_str()));
                state.view.clone()
            };
            let before = mem::replace(&mut *self.shown.view.lock().unwrap(), view.clone());
            if view == before {
                continue;
            }
            (self.tell)(Change::View(Box::new(view)));
            sleep(FRAME).await;
        }
    }

    // MARK: Tasks

    fn spawn(self: &Rc<Self>, work: impl Future<Output = ()> + 'static) -> AbortHandle {
        let this = self.clone();
        let task = async move {
            if AssertUnwindSafe(work).catch_unwind().await.is_err() {
                this.break_down();
            }
        };
        spawn_local(task).abort_handle()
    }

    /// Does this to the end, even when whoever waits for it is stopped.
    async fn see_through<T: 'static>(self: &Rc<Self>, work: impl Future<Output = T> + 'static) -> T {
        let (done, result) = oneshot::channel();
        self.spawn(async move { _ = done.send(work.await) });
        match result.await {
            Ok(result) => result,
            // It broke down, and the user has been told.
            Err(_) => std::future::pending().await,
        }
    }

    /// Has the bot do this until it's done or the user cuts in.
    fn start_turn(self: &Rc<Self>, work: impl AsyncFnOnce(&Rc<Self>) -> Result<()> + 'static) {
        let this = self.clone();
        let task = self.spawn(async move {
            if let Err(error) = work(&this).await {
                this.fail(error);
            }
        });
        self.change().turn = Some(Turn { task, is_stopped: Rc::default() });
    }

    fn stop_turn(&self) {
        if let Some(turn) = &self.now().turn {
            turn.is_stopped.set(true);
            turn.task.abort();
        }
    }

    /// Something panicked, so what's left can't be trusted. Say so, and let them start over.
    fn break_down(&self) {
        self.stop_turn();
        self.leave_call();
        self.set_deletion(None);
        let state = &mut *self.change();
        if let Ok(mouth) = &state.mouth {
            mouth.stop();
        }
        state.brain = None;
        state.all_drafts().for_each(|draft| (draft.is_sending, draft.is_importing, draft.dictation) = (false, false, None));
        (state.view.is_hands_free, state.view.is_muted, state.view.glance) = (false, false, None);
        state.view.phase = Phase::Broken("Something went wrong inside T3Bot. Try again to start over.".into());
    }

    fn fail(self: &Rc<Self>, error: Error) {
        let current = self.now().current().to_string();
        let error = self.explain(&current, error);
        self.change().view.problem = Some(error.to_string());
        match &error {
            Error::Unreachable(words) | Error::Closed(words) => self.say_aloud(words),
            _ => self.say_aloud("Sorry, something went wrong."),
        }
        // Stay out of hands-free, or a lasting fault would repeat itself out loud.
        self.change().view.phase = Phase::Thinking;
        self.set_hands_free(false);
        self.settle();
    }

    // MARK: Starting

    fn load(self: &Rc<Self>) {
        self.change().view.phase = Phase::Loading("Starting up…".into());
        let this = self.clone();
        self.spawn(async move {
            if let Err(error) = this.wake_up().await {
                this.change().view.phase = Phase::Broken(error.to_string());
            }
        });
    }

    async fn wake_up(self: &Rc<Self>) -> Result<()> {
        let mut client = T3Client::new(self.setup.t3.clone())?;
        client.connection = T3Credential::load(&self.setup.sign_in()).and_then(|it| (self.setup.connect)(&self.setup, &it));
        self.change().client = Some(client.clone());
        let models = if self.now().is_direct() {
            #[cfg(not(feature = "direct"))]
            unreachable!();
            #[cfg(feature = "direct")]
            self.reach_agents(client).await?
        } else {
            BrainModel::available(&self.setup.t3_home.join("caches"))
        };
        let (current, model) = {
            let state = &mut *self.change();
            (state.models, state.brains) = (models, HashMap::new());
            let current = state.view.roster.current().clone();
            let Some(model) = state.model_for(&current).map(BrainModel::id) else {
                return Err(Error::new("I can't find a provider that's ready in T3 Code. Set one up there, then try again."));
            };
            (current, model)
        };
        {
            let state = &mut *self.change();
            state.choose_model(model);
            state.view.voices = voices::all().map(String::from).collect();
            state.view.voices.sort();
        }
        self.load_voice().await;
        self.load_ears().await;
        self.change().view.phase = Phase::Loading("Waking up the brain…".into());
        // Whose home is where comes from the ledger, so it has to be up to date first.
        self.observe();
        let brain = self.brain_of(&current)?;
        // A bot whose home can't be reached now stays, and the user can talk to the others meanwhile.
        let away = match self.wake(&current.id, &brain).await {
            Err(error @ (Error::Unreachable(_) | Error::Closed(_))) => Some(self.explain(&current.id, error)),
            woken => woken.map(|()| None)?,
        };
        // It's gone by now if the approval ran out.
        let connection = self.now().connection();
        if let Some(connection) = connection {
            self.watch(connection);
        }
        let lines = self.history(&brain).await;
        {
            let state = &mut *self.change();
            state.view.lines = lines;
            state.brain = Some(brain.clone());
            let missing = [state.mouth.as_ref().err(), state.ears.as_ref().err().filter(|_| state.view.has_microphone)];
            let missing: Vec<_> = missing.into_iter().flatten().map(Error::to_string).collect();
            if !missing.is_empty() {
                state.view.problem = Some(format!("{} You can still type to me.", missing.join(" ")));
            }
            if let Some(away) = away {
                state.view.problem = Some(away.to_string());
            }
        }
        self.start_hotkey().await;
        self.keep_ready();
        self.change().view.phase = Phase::Ready;
        self.get_ready();
        self.shelve_all();
        self.watch_threads(brain);
        self.keep_in_sync();
        Ok(())
    }

    async fn load_voice(&self) {
        if self.now().mouth.is_ok() {
            return;
        }
        self.change().view.phase = Phase::Loading("Getting the voice ready…".into());
        let (load, models) = (self.setup.senses.load_voice.clone(), self.setup.models());
        let voice = elsewhere(move || load(&models)).await.map_err(Error::new);
        let state = &mut *self.change();
        let chosen = &state.view.roster.current().voice;
        let senses = &self.setup.senses;
        let stream = senses.elevenlabs.clone().map(crate::voice::elevenlabs::Stream::new);
        state.mouth = voice.map(|voice| Rc::new(Mouth::new(voice, senses.line.clone(), chosen, stream)));
        state.tune();
    }

    async fn load_ears(&self) {
        let may_listen = (self.setup.senses.may_listen)().await;
        self.change().view.has_microphone = may_listen;
        if !may_listen {
            self.change().ears = Err(Error::new(NO_MICROPHONE));
        }
        if !may_listen || self.now().ears.is_ok() {
            return;
        }
        self.change().view.phase = Phase::Loading("Getting speech recognition ready…".into());
        let (load, models, later) = (self.setup.senses.load_ears.clone(), self.setup.models(), self.later.clone());
        let progress = move |Progress { part, bytes }| {
            let show = move |bots: &Rc<Bots>| {
                // One that comes late must not bring this back.
                if part < 1.0 && bots.now().ears.is_err() && matches!(bots.now().view.phase, Phase::Loading(_)) {
                    let percent = (part * 100.0) as u32;
                    // Short enough for one line in the smallest window, with the size kept together.
                    let what = match bytes {
                        Some(it) => format!("Getting speech recognition… {percent}% of {}\u{a0}MB", (it as f64 / 1e6).round()),
                        None => format!("Getting speech recognition ready… {percent}%"),
                    };
                    bots.change().view.phase = Phase::Loading(what);
                }
            };
            if let Some(later) = later.upgrade() {
                _ = later.send(Box::new(show));
            }
        };
        let ears = elsewhere(move || load(&models, &progress)).await.map_err(Error::new);
        self.change().ears = ears;
    }

    /// What was said before, or nothing when T3 Code can't say. Put it in the view before the next await, or its
    /// pictures get lost.
    async fn history(&self, brain: &Brain) -> Vec<Line> {
        let history = brain.history().await.unwrap_or_default();
        let mut lines = vec![];
        for brain::Line { created_at, mut kind, text, input, image_count } in history {
            if let brain::Kind::SentThread(id) = &mut kind
                && let Some(contact) = self.now().view.contacts.iter().find(|c| c.thread.id == *id)
            {
                id.clone_from(&contact.name);
            }
            let images = input.images().iter().map(|image| self.keep(image.clone())).collect();
            let id = {
                let mut state = self.state.borrow_mut();
                state.last_line += 1;
                state.last_line
            };
            lines.push(Line { created_at, id, kind, text, images, image_count });
        }
        lines
    }

    /// Lets the page show this picture for as long as a message or draft has it.
    fn keep(&self, image: ChatImage) -> Picture {
        let picture = Picture { id: Uuid::new_v4().to_string(), name: image.name.clone() };
        self.shown.images.lock().unwrap().insert(picture.id.clone(), image);
        picture
    }

    fn save(&self) {
        self.observe();
        let settings = {
            let state = self.now();
            #[cfg(feature = "direct")]
            let (roster, direct) = state.saved();
            #[cfg(not(feature = "direct"))]
            let roster = state.view.roster.clone();
            Settings {
                bots: Some(roster),
                pause: Some(state.view.pause),
                speed: Some(state.view.speed),
                speaks_up: Some(state.view.speaks_up),
                shows_in_tray: Some(state.view.shows_in_tray),
                theme: Some(state.view.theme),
                keeps_ready: Some(state.view.keeps_ready),
                alerts: Some(state.view.alerts),
                attention: Some(state.view.attention.clone()),
                shortcut: Some(state.shortcut.clone()),
                watches: state.watches.clone(),
                labels: Some(state.labels.clone()),
                group: state.group.clone(),
                sync: Some(state.ledger.clone()),
                #[cfg(feature = "direct")]
                direct: Some(direct),
            }
        };
        if let Err(error) = settings.save(&self.setup.settings()) {
            eprintln!("T3Bot couldn't save its settings: {error}");
        }
    }

    // MARK: Connection

    /// Asks the user, in the browser, to let T3Bot talk to T3 Code directly.
    fn connect(self: &Rc<Self>) {
        if self.now().view.is_connecting || self.now().brain.is_none() {
            return;
        }
        self.change().view.is_connecting = true;
        let this = self.clone();
        self.spawn(async move {
            let result = this.sign_in().await;
            let state = &mut *this.change();
            state.view.is_connecting = false;
            if let Err(error) = result {
                state.view.problem = Some(error.to_string());
            }
        });
    }

    async fn sign_in(self: &Rc<Self>) -> Result<()> {
        let server = sign_in::local_server(&self.setup.t3_home)
            .ok_or_else(|| Error::new(format!("T3 Code isn't running on this {COMPUTER}.")))?;
        let credential = sign_in::run(&server, |page| (self.tell)(Change::Open(page.to_string()))).await?;
        credential.save(&self.setup.sign_in())?;
        let Some(connection) = (self.setup.connect)(&self.setup, &credential) else { return Ok(()) };
        self.use_connection(Some(connection.clone()));
        self.watch(connection);
        self.shelve_all();
        self.sync_wanted.notify_one();
        self.change().view.problem = None;
        (self.tell)(Change::Front);
        self.get_ready();
        Ok(())
    }

    fn watch(&self, connection: T3Connection) {
        let state = &mut *self.change();
        state.overview = Some(Overview::new(connection));
        state.view.is_connected = true;
    }

    fn sign_out(&self) {
        _ = std::fs::remove_file(self.setup.sign_in());
        {
            let state = &mut *self.change();
            (state.overview, state.view.is_connected) = (None, false);
        }
        self.use_connection(None);
    }

    fn use_connection(&self, connection: Option<T3Connection>) {
        let state = &mut *self.change();
        if let Some(client) = &mut state.client {
            client.connection = connection.clone();
        }
        #[cfg(feature = "direct")]
        if let Some(direct) = &state.direct {
            direct.use_connection(connection.clone());
        }
        for brain in state.brains.values().chain(state.watcher.as_ref().map(|(_, brain)| brain)) {
            brain.use_connection(connection.clone());
        }
    }

    /// Uses the time before the user's next words to wake the brain and look at every machine.
    fn get_ready(self: &Rc<Self>) {
        let (overview, brain) = (self.now().overview.clone(), self.now().brain.clone());
        if let Some(overview) = overview {
            let this = self.clone();
            self.spawn(async move {
                overview.refresh();
                overview.report(Duration::from_secs(6)).await;
                let contacts = this.now().contacts(&overview);
                {
                    let view = &mut this.change().view;
                    view.contacts = contacts;
                    // Pick up a new nickname.
                    let thread = view.contact.as_ref().map(|contact| &contact.thread);
                    if let Some(now) = view.contacts.iter().find(|it| Some(&it.thread) == thread) {
                        view.contact = Some(now.clone());
                    }
                }
                // The titles from before may miss a rename.
                overview.catch_up(Duration::from_secs(6)).await;
                let unlabelled = this.now().unlabelled(&overview);
                this.label(unlabelled);
            });
        }
        if !self.now().is_direct()
            && let Some(brain) = brain
        {
            self.spawn(async move { brain.wake_if_asleep().await });
        }
    }

    async fn wake(self: &Rc<Self>, id: &str, brain: &Brain) -> Result<()> {
        let (this, id, brain) = (self.clone(), id.to_string(), brain.clone());
        self.see_through(async move {
            let thread = match brain.prepare().await {
                // The approval ran out or was taken back. Carry on the slower way.
                Err(Error::SignedOut) => {
                    this.sign_out();
                    brain.prepare().await?
                }
                thread => thread?,
            };
            // The bot may have moved to its home computer's thread meanwhile, and this is the brain from before.
            if this.now().brains.get(&id).is_some_and(|known| known.is_same(&brain)) {
                this.edit(&id, |bot| (bot.thread, bot.taught) = (Some(thread), brain.taught()));
                this.shelve(&id);
                return Ok(());
            }
            // It started here just as the bot moved to its home computer, so it's a second conversation.
            let has_moved = this.now().view.roster.get(&id).is_some_and(|bot| bot.home.is_some());
            let connection = this.now().connection();
            if let Some(connection) = connection.filter(|_| has_moved && !brain.is_elsewhere()) {
                _ = connection.organize(&thread, "archive").await;
            }
            Ok(())
        })
        .await
    }

    // MARK: Acting

    fn act(self: &Rc<Self>, act: Act) {
        let current = self.now().current().to_string();
        match act {
            Act::Type { bot, text } => {
                if self.now().view.draft.text.is_empty() {
                    self.get_ready();
                }
                // Windows that open later still get it, but nobody hears of it.
                if bot == current {
                    self.shown.view.lock().unwrap().draft.text = text.clone();
                }
                if let Some(draft) = self.state.borrow_mut().draft_of(&bot) {
                    draft.text = text;
                }
            }
            Act::Submit => self.submit(),
            Act::RemoveImage { id } => self.change().view.draft.images.retain(|image| image.id != id),
            Act::DismissDraftProblem => self.change().view.draft.problem = None,
            Act::Stop => self.stop(),
            Act::Talk => self.talk(),
            Act::SendRecording => self.send_recording(),
            Act::CancelRecording => self.cancel_recording(),
            Act::StartDictation => self.start_dictation(),
            Act::FinishDictation => self.finish_dictation(),
            Act::CancelDictation => self.cancel_dictation(),
            Act::StartCall => self.set_hands_free(true),
            Act::HangUp => self.hang_up(),
            Act::ToggleMute => self.toggle_mute(),
            Act::TalkTo { thread } => self.talk_to(thread),
            Act::SwitchTo { id } => self.open_chat(&id),
            Act::PutThrough { id } => self.switch_to(&id),
            Act::Make { name, job, voice, appearance } => {
                let voice = Some(voice.as_str()).filter(|voice| !voice.is_empty());
                match self.make(&name, &job, voice, appearance) {
                    Some(id) => self.open_chat(&id),
                    None => self.say_taken(&name),
                }
            }
            Act::Delete { id } => self.delete(&id),
            Act::Rename { id, name } => self.rename(&id, &name),
            Act::ChangeJob { id, job } => self.change_job(&id, &job),
            Act::TeamUp { bot, with } => self.regroup(|roster| roster.team_up(&bot, &with)),
            Act::MoveTo { bot, group } => self.regroup(|roster| roster.move_to(&bot, group.as_deref())),
            Act::MakeGroup { bot } => self.regroup(|roster| roster.make_group(bot.as_deref())),
            Act::RenameGroup { id, name } => {
                let name = tidy(&name);
                self.regroup(|roster| {
                    if let Some(group) = roster.group_mut(&id).filter(|_| !name.is_empty()) {
                        group.name = name;
                    }
                });
            }
            Act::SetTeam { id, on } => self.regroup(|roster| {
                if let Some(group) = roster.group_mut(&id) {
                    group.is_team = on;
                }
            }),
            Act::RemoveGroup { id } => self.regroup(|roster| roster.remove_group(&id)),
            Act::ChooseAppearance { id, appearance } => {
                self.edit(&id, |bot| bot.choose_appearance(appearance));
                self.shelve(&id);
            }
            Act::UseOriginalIcon => self.set_icon(None, &current),
            Act::ChooseModel { id } => self.choose_model(id),
            Act::ChooseVoice { name } => self.choose_voice(name),
            Act::PreviewVoice => self.preview_voice(),
            Act::PauseHotkey => self.pause_hotkey(),
            Act::ChooseShortcut { keys } => self.choose_shortcut(keys),
            Act::ChoosePause { pause } => {
                self.change().view.pause = pause;
                self.save();
            }
            Act::ChooseSpeed { speed } => {
                self.change().view.speed = speed;
                self.save();
                // A bot with a speed of its own sounds no different.
                let is_own = self.now().view.roster.current().speed.is_some();
                if is_own { self.now().tune() } else { self.try_out_speed() }
            }
            Act::ChooseBotSpeed { speed } => {
                self.edit(&current, |bot| bot.speed = speed);
                self.try_out_speed();
            }
            Act::ChooseTheme { theme } => {
                self.change().view.theme = theme;
                self.save();
            }
            Act::ChooseAlerts { alerts } => {
                self.change().view.choose_alerts(alerts);
                self.save();
            }
            Act::Look { on } => {
                if self.change().view.look(on) {
                    self.save();
                }
            }
            Act::SpeakUp { on } => {
                self.change().view.speaks_up = on;
                self.save();
            }
            Act::ShowInTray { on } => {
                self.change().view.shows_in_tray = on;
                self.save();
            }
            Act::KeepReady { on } => {
                self.change().view.keeps_ready = on;
                self.keep_ready();
                self.save();
            }
            Act::Connect => self.connect(),
            #[cfg(feature = "direct")]
            Act::RunWith { runner } => self.run_with(runner),
            #[cfg(feature = "direct")]
            Act::CheckAgents => self.act(Act::TryAgain),
            #[cfg(feature = "direct")]
            Act::Decide { thread, request, allows } => self.decide(&thread, &request, allows),
            Act::NewConversation => self.new_conversation(),
            Act::DismissProblem => self.change().view.problem = None,
            Act::TryAgain => {
                if matches!(self.now().view.phase, Phase::Broken(_)) {
                    self.load();
                }
            }
        }
    }

    /// Sends what the user says next to this thread, or back to the bot without one.
    fn talk_to(&self, thread: Option<ThreadRef>) {
        let state = &mut *self.change();
        state.last_passed_on = Timestamp::now();
        let view = &mut state.view;
        view.contact = view.contacts.iter().chain(&view.contact).find(|it| Some(&it.thread) == thread.as_ref()).cloned();
    }

    fn choose_voice(self: &Rc<Self>, name: String) {
        let bot = self.now().view.roster.current().clone();
        if name == bot.voice || !self.now().view.voices.contains(&name) {
            return;
        }
        self.edit(&bot.id, |bot| bot.voice = name.clone());
        let Ok(mouth) = self.now().mouth.clone() else { return };
        if self.now().brain.is_none() {
            return self.now().tune();
        }
        self.interrupt();
        self.change().view.phase = Phase::Speaking;
        self.start_turn(async move |this| {
            this.now().tune();
            mouth.preview_local(&name);
            mouth.finish().await;
            this.settle();
            Ok(())
        });
    }

    /// Lets the user hear the current bot at its new speed, in the voice it really speaks with.
    fn try_out_speed(self: &Rc<Self>) {
        let Ok(mouth) = self.now().mouth.clone() else { return };
        if self.now().brain.is_none() {
            return self.now().tune();
        }
        self.interrupt();
        self.change().view.phase = Phase::Speaking;
        self.start_turn(async move |this| {
            this.now().tune();
            if !mouth.preview_elevenlabs() {
                mouth.preview_local(&this.now().view.roster.current().voice);
            }
            mouth.finish().await;
            this.settle();
            Ok(())
        });
    }

    fn preview_voice(self: &Rc<Self>) {
        if self.now().view.phase != Phase::Ready || self.now().deletion.is_some() {
            return;
        }
        let Ok(mouth) = self.now().mouth.clone() else {
            self.change().view.problem = Some("The voice isn’t ready. Try restarting T3Bot.".into());
            return;
        };
        if !mouth.preview_elevenlabs() {
            return;
        }
        self.change().view.phase = Phase::Speaking;
        self.start_turn(async move |this| {
            mouth.finish().await;
            this.settle();
            Ok(())
        });
    }

    fn choose_model(self: &Rc<Self>, id: String) {
        let found = {
            let state = self.now();
            let model = state.models.iter().find(|model| model.id() == id && id != state.view.model).cloned();
            model.zip(state.brain.clone())
        };
        let Some((model, brain)) = found else { return };
        let current = self.now().current().to_string();
        if let Some(home) = self.away(&current) {
            let name = self.now().view.roster.current().name.clone();
            self.change().view.problem =
                Some(format!("{name} thinks with the brain chosen on {home}, where its conversation is."));
            return;
        }
        let previous = self.now().view.model.clone();
        let bot = self.now().current().to_string();
        self.change().choose_model(id.clone());
        let this = self.clone();
        self.spawn(async move {
            if brain.use_model(model).await.is_ok() {
                this.edit(&bot, |bot| bot.model = Some(id));
                this.change().view.problem = None;
                return;
            }
            let state = &mut *this.change();
            if state.current() == bot {
                state.choose_model(previous);
            }
            state.view.problem = Some("I couldn't switch brains. If it's busy, try again when it's done.".into());
        });
    }
}
