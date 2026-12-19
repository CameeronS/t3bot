//! What the screens show and what the user can do on them. The screens only draw a `View` and send `Act`s
//! back, so everything the app knows lives in Rust.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, Serializer, ser::SerializeStruct};
use t3bot_core::{
    orders::ThreadRef,
    overview::Contact,
    roster::{Appearance, Profile, Roster},
    speed::Speed,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "is", content = "what", rename_all = "camelCase")]
pub enum Phase {
    Loading(String),
    Ready,
    /// Recording, or in a call and waiting for someone to talk.
    Listening,
    /// Taking down words for the draft.
    Dictating,
    Transcribing,
    Thinking,
    Speaking,
    Broken(String),
}

/// What the bot's face does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mood {
    Asleep,
    Awake,
    Listening,
    Thinking,
    Speaking,
}

/// How long a silence means "I'm done talking" in a call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pause {
    Short,
    #[default]
    Normal,
    Long,
}

/// Light or dark for the chat and Settings. The call bar is always dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Why a bot wants the user to come and look, from least to most pressing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Attention {
    Message,
    Finished,
    Question,
}

/// How bots let the user know they have something for them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Alerts {
    /// Markers, a flash of the taskbar or Dock while the chat is in the background, and the bot mentions it.
    #[default]
    On,
    /// Only the markers.
    Quiet,
    Off,
}

/// A picture the page gets from `t3bot://image/ID`, so it isn't sent along with every change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Picture {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub created_at: Option<String>,
    /// Stays the same while the line grows.
    pub id: u64,
    pub kind: t3bot_core::brain::Kind,
    pub text: String,
    pub images: Vec<Picture>,
    /// Can be more than `images`, for messages from before the app started.
    pub image_count: usize,
}

/// Another bot's chat, open in the window during a call. The call itself stays with the current bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Glance {
    pub bot: String,
    /// None until T3 Code has said what's in it.
    pub lines: Option<Vec<Line>>,
}

/// A bot's unsent message. It survives switching bots and failed sends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    /// Only for showing. The page owns the text while the user types, and takes this one over when `revision`
    /// changes or another bot's draft appears. Then their typing never jumps back.
    pub text: String,
    /// Goes up each time the app itself changes the text.
    pub revision: u64,
    /// The words so far while dictating, shown after the text until the user accepts them.
    pub dictation: Option<String>,
    pub images: Vec<Picture>,
    pub problem: Option<String>,
    pub is_sending: bool,
    pub is_importing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub provider: String,
}

/// What runs the bots' own conversations.
#[cfg(feature = "direct")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Runner {
    #[default]
    T3Code,
    Claude,
    Codex,
}

/// Running the bots' own conversations outside T3 Code.
#[cfg(feature = "direct")]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Agents {
    /// The user's choice.
    pub runner: Runner,
    pub switch_blocked: bool,
    /// Such as "Claude Code 2.1.352". Nothing while looking, or when there's a problem.
    pub found: Option<String>,
    /// Why they can't run that way, in words the user can act on.
    pub problem: Option<String>,
    /// What bots wait for the user to allow, the oldest first.
    pub approvals: Vec<Approval>,
}

#[cfg(feature = "direct")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    pub thread: String,
    /// The bot's name.
    pub title: String,
    pub request: String,
    /// The agent's name for it, such as "Bash".
    pub tool: String,
    /// The whole command, file or other input.
    pub input: String,
    pub about: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub phase: Phase,
    /// The current bot's conversation.
    pub lines: Vec<Line>,
    /// What the window shows in place of that, if anything.
    pub glance: Option<Glance>,
    pub problem: Option<String>,
    pub roster: Roster,
    /// The bots with an icon of their own, each with a number that changes along with the picture. The page
    /// gets it from `t3bot://icon/ID?NUMBER`.
    pub icons: Vec<(String, u64)>,
    pub draft: Draft,
    /// The thread the user's words go to, or none when they're talking to the bot itself.
    pub contact: Option<Contact>,
    pub contacts: Vec<Contact>,
    /// The ones to choose from. Older models are left out, unless one is in use.
    pub models: Vec<Model>,
    pub model: String,
    pub voices: Vec<String>,
    /// The hold-to-talk keys the way this computer writes them, such as ⌃ ⌥ Space or Ctrl Alt Space.
    pub shortcut: Vec<String>,
    pub has_microphone: bool,
    /// Whether the system tells T3Bot about the hold-to-talk keys.
    pub has_hotkey: bool,
    pub is_hands_free: bool,
    pub is_muted: bool,
    pub is_hearing_speech: bool,
    /// The recording goes on without holding the hotkey, until it's pressed again.
    pub is_locked: bool,
    /// Whether the microphone stays open between recordings, so they start at once.
    pub keeps_ready: bool,
    /// Whether T3 Code has approved a direct connection, which makes everything quicker.
    pub is_connected: bool,
    pub is_connecting: bool,
    pub pause: Pause,
    /// How fast bots talk that have no speed of their own.
    pub speed: Speed,
    pub speaks_up: bool,
    pub shows_in_tray: bool,
    pub theme: Theme,
    #[cfg(feature = "direct")]
    pub agents: Agents,
    /// The most pressing thing each bot has that the user hasn't seen, by bot.
    pub attention: BTreeMap<String, Attention>,
    pub alerts: Alerts,
    /// Whether the chat window is in front, so the user sees what the current bot says. The page doesn't need it.
    pub is_looking: bool,
}

impl View {
    pub fn new(roster: Roster) -> Self {
        Self {
            phase: Phase::Loading("Starting up…".into()),
            lines: vec![],
            glance: None,
            problem: None,
            roster,
            icons: vec![],
            draft: Draft::default(),
            contact: None,
            contacts: vec![],
            models: vec![],
            model: String::new(),
            voices: vec![],
            shortcut: if cfg!(target_os = "macos") { ["⌃", "⌥", "Space"] } else { ["Ctrl", "Alt", "Space"] }
                .map(String::from)
                .to_vec(),
            has_microphone: true,
            has_hotkey: true,
            is_hands_free: false,
            is_muted: false,
            is_hearing_speech: false,
            is_locked: false,
            keeps_ready: true,
            is_connected: false,
            is_connecting: false,
            pause: Pause::default(),
            speed: Speed::NORMAL,
            speaks_up: true,
            shows_in_tray: true,
            theme: Theme::default(),
            #[cfg(feature = "direct")]
            agents: Agents::default(),
            attention: BTreeMap::new(),
            alerts: Alerts::default(),
            is_looking: false,
        }
    }

    /// The bot whose chat the window shows. During a call the user can be talking to another one.
    pub fn shown(&self) -> &Profile {
        let glanced = self.glance.as_ref().and_then(|glance| self.roster.get(&glance.bot));
        glanced.unwrap_or(self.roster.current())
    }

    /// Puts a bot's conversation in the window, unless the user has moved on to another one.
    pub fn show_lines(&mut self, bot: &str, lines: Vec<Line>) {
        match &mut self.glance {
            Some(glance) if glance.bot == bot => glance.lines = Some(lines),
            _ if self.roster.current().id == bot => self.lines = lines,
            _ => {}
        }
    }

    /// How fast this bot talks: at its own speed, or everyone's.
    pub fn speed_of(&self, bot: &Profile) -> Speed {
        bot.speed.unwrap_or(self.speed)
    }

    /// Marks a bot as having this for the user, unless they're looking at it or talking to it already. Returns
    /// whether that's more pressing than what it had.
    pub fn notice(&mut self, bot: &str, what: Attention) -> bool {
        let is_seen = self.is_looking && (bot == self.shown().id || bot == self.roster.current().id);
        if self.alerts == Alerts::Off || is_seen || self.roster.get(bot).is_none() {
            return false;
        }
        if self.attention.get(bot).is_some_and(|before| *before >= what) {
            return false;
        }
        self.attention.insert(bot.into(), what);
        true
    }

    /// The user has seen what this bot has for them. Returns whether it had anything.
    pub fn read(&mut self, bot: &str) -> bool {
        self.attention.remove(bot).is_some()
    }

    /// The chat window came to the front, or left it. Returns whether that read anything.
    pub fn look(&mut self, on: bool) -> bool {
        self.is_looking = on;
        let shown = self.shown().id.clone();
        on && self.read(&shown)
    }

    /// Takes back what was saved before a restart, for the bots that are still there.
    pub fn remember(&mut self, mut saved: BTreeMap<String, Attention>) {
        if self.alerts == Alerts::Off {
            return;
        }
        saved.retain(|bot, _| self.roster.get(bot).is_some());
        self.attention = saved;
    }

    pub fn choose_alerts(&mut self, alerts: Alerts) {
        self.alerts = alerts;
        if alerts == Alerts::Off {
            self.attention.clear();
        }
    }

    /// A line for each bot but this one with something the user hasn't seen, for the bot they're talking to.
    pub fn waiting(&self, except: &str) -> Vec<String> {
        if self.alerts != Alerts::On {
            return vec![];
        }
        let line = |bot: &Profile| {
            let what = match self.attention.get(&bot.id)? {
                Attention::Message => "has a new message for the user",
                Attention::Finished => "finished something the user hasn't seen",
                Attention::Question => "has a question for the user",
            };
            Some(format!("{} {what}.", bot.name))
        };
        self.roster.bots().iter().filter(|bot| bot.id != except).filter_map(line).collect()
    }

    pub fn is_usable(&self) -> bool {
        !matches!(self.phase, Phase::Loading(_) | Phase::Broken(_))
    }

    pub fn is_dictating(&self) -> bool {
        matches!(self.phase, Phase::Dictating | Phase::Transcribing)
    }

    /// For the bot, with the hotkey. A call only listens.
    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Listening && !self.is_hands_free
    }

    pub fn can_dictate(&self) -> bool {
        self.phase == Phase::Ready && self.has_microphone && !self.is_hands_free && !self.draft.is_sending
    }

    pub fn can_submit(&self) -> bool {
        self.phase == Phase::Ready || self.phase == Phase::Listening && self.is_hands_free && !self.is_hearing_speech
    }

    pub fn status(&self) -> String {
        match &self.phase {
            Phase::Loading(what) | Phase::Broken(what) => return what.clone(),
            Phase::Ready if self.has_microphone && self.has_hotkey => {
                return format!("Hold {} to talk", crate::bot::joined(&self.shortcut));
            }
            Phase::Ready => "Ready to chat",
            Phase::Dictating => "Dictating…",
            Phase::Transcribing => "Transcribing…",
            Phase::Listening if self.is_muted => "Microphone muted",
            Phase::Listening if self.is_hearing_speech => "Hearing you…",
            Phase::Listening if self.is_locked => "Recording…",
            Phase::Listening => "Listening…",
            Phase::Thinking if self.draft.is_sending => "Sending…",
            Phase::Thinking => "Thinking…",
            Phase::Speaking => "Speaking…",
        }
        .into()
    }

    pub fn mood(&self) -> Mood {
        match self.phase {
            Phase::Loading(_) | Phase::Broken(_) => Mood::Asleep,
            Phase::Ready => Mood::Awake,
            Phase::Listening if self.is_muted => Mood::Awake,
            Phase::Dictating | Phase::Listening => Mood::Listening,
            Phase::Transcribing | Phase::Thinking => Mood::Thinking,
            Phase::Speaking => Mood::Speaking,
        }
    }
}

/// A custom picture takes precedence until the user removes it.
#[derive(Debug, PartialEq, Eq)]
pub enum Icon {
    Picture(u64),
    Face(Appearance),
}

impl Icon {
    pub fn for_bot(bot: &Profile, picture: Option<u64>) -> Self {
        picture.map_or_else(|| Self::Face(bot.appearance()), Self::Picture)
    }
}

/// What the page knows about a bot.
#[derive(Serialize)]
struct Bot<'a> {
    id: &'a str,
    name: &'a str,
    job: &'a str,
    voice: &'a str,
    /// None follows everyone's speed.
    speed: Option<Speed>,
    #[serde(flatten)]
    appearance: Appearance,
    icon: Option<u64>,
    attention: Option<Attention>,
    /// None for one on its own, also when its group is gone.
    group: Option<&'a str>,
}

#[derive(Serialize)]
struct Person<'a> {
    thread: &'a ThreadRef,
    name: &'a str,
    machine: &'a str,
}

impl<'a> From<&'a Contact> for Person<'a> {
    fn from(contact: &'a Contact) -> Self {
        Self { thread: &contact.thread, name: &contact.name, machine: &contact.machine }
    }
}

impl Serialize for View {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let bot = |bot: &'_ Profile| self.icons.iter().find(|(id, _)| *id == bot.id).map(|(_, version)| *version);
        let bots: Vec<_> = self
            .roster
            .bots()
            .iter()
            .map(|it| Bot {
                id: &it.id,
                name: &it.name,
                job: &it.job,
                voice: &it.voice,
                speed: it.speed,
                appearance: it.appearance(),
                icon: bot(it),
                attention: self.attention.get(&it.id).copied(),
                group: self.roster.group_of(&it.id).map(|group| group.id.as_str()),
            })
            .collect();
        let mut view = to.serialize_struct("View", if cfg!(feature = "direct") { 37 } else { 36 })?;
        view.serialize_field("phase", &self.phase)?;
        view.serialize_field("status", &self.status())?;
        view.serialize_field("mood", &self.mood())?;
        view.serialize_field("isUsable", &self.is_usable())?;
        view.serialize_field("isDictating", &self.is_dictating())?;
        view.serialize_field("isRecording", &self.is_recording())?;
        view.serialize_field("canDictate", &self.can_dictate())?;
        view.serialize_field("canSubmit", &self.can_submit())?;
        view.serialize_field("lines", &self.lines)?;
        view.serialize_field("glance", &self.glance)?;
        view.serialize_field("problem", &self.problem)?;
        view.serialize_field("bots", &bots)?;
        view.serialize_field("groups", self.roster.groups())?;
        view.serialize_field("current", &self.roster.current().id)?;
        view.serialize_field("draft", &self.draft)?;
        view.serialize_field("contact", &self.contact.as_ref().map(Person::from))?;
        view.serialize_field("contacts", &self.contacts.iter().map(Person::from).collect::<Vec<_>>())?;
        view.serialize_field("models", &self.models)?;
        view.serialize_field("model", &self.model)?;
        view.serialize_field("voices", &self.voices)?;
        view.serialize_field("shortcut", &self.shortcut)?;
        view.serialize_field("hasMicrophone", &self.has_microphone)?;
        view.serialize_field("hasHotkey", &self.has_hotkey)?;
        view.serialize_field("isHandsFree", &self.is_hands_free)?;
        view.serialize_field("isMuted", &self.is_muted)?;
        view.serialize_field("isHearingSpeech", &self.is_hearing_speech)?;
        view.serialize_field("isLocked", &self.is_locked)?;
        view.serialize_field("keepsReady", &self.keeps_ready)?;
        view.serialize_field("isConnected", &self.is_connected)?;
        view.serialize_field("isConnecting", &self.is_connecting)?;
        view.serialize_field("pause", &self.pause)?;
        view.serialize_field("speed", &self.speed)?;
        view.serialize_field("speaksUp", &self.speaks_up)?;
        view.serialize_field("showsInTray", &self.shows_in_tray)?;
        view.serialize_field("theme", &self.theme)?;
        #[cfg(feature = "direct")]
        view.serialize_field("agents", &self.agents)?;
        view.serialize_field("alerts", &self.alerts)?;
        view.end()
    }
}

/// Something the user did. The page sends it as `{"do": "switchTo", "id": "…"}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Act {
    /// The user typed. Nothing comes back for this, so a slow answer can't undo their next key.
    Type {
        /// The bot they were writing to, which may no longer be the current one.
        bot: String,
        text: String,
    },
    Submit,
    RemoveImage {
        id: String,
    },
    DismissDraftProblem,
    /// Stops the reply.
    Stop,
    /// Starts a recording, as holding the hotkey does.
    Talk,
    SendRecording,
    CancelRecording,
    StartDictation,
    FinishDictation,
    CancelDictation,
    StartCall,
    HangUp,
    ToggleMute,
    /// Sends what the user says next to this thread, or back to the bot without one.
    TalkTo {
        thread: Option<ThreadRef>,
    },
    /// Opens a bot's chat. During a call the user goes on talking to the bot on the line.
    SwitchTo {
        id: String,
    },
    /// Has the user talk to this bot from now on, and takes a call along.
    PutThrough {
        id: String,
    },
    /// Makes a bot and opens its chat. An empty voice means any.
    Make {
        name: String,
        job: String,
        voice: String,
        appearance: Option<Appearance>,
    },
    ChooseAppearance {
        id: String,
        appearance: Appearance,
    },
    Delete {
        id: String,
    },
    Rename {
        id: String,
        name: String,
    },
    /// Puts a bot on another one's team, or makes the two of them one.
    TeamUp {
        bot: String,
        with: String,
    },
    /// Puts a bot in a group or team, or on its own without one.
    MoveTo {
        bot: String,
        group: Option<String>,
    },
    /// Makes a group, with this bot in it if there is one.
    MakeGroup {
        bot: Option<String>,
    },
    RenameGroup {
        id: String,
        name: String,
    },
    /// Makes a group a team, or a team an ordinary group.
    SetTeam {
        id: String,
        on: bool,
    },
    /// Its bots stay, on their own.
    RemoveGroup {
        id: String,
    },
    ChangeJob {
        id: String,
        job: String,
    },
    UseOriginalIcon,
    ChooseModel {
        id: String,
    },
    ChooseVoice {
        name: String,
    },
    PreviewVoice,
    /// Lets go of the hotkey while the user presses a new one.
    PauseHotkey,
    /// The new hotkey such as "Control+Alt+Space", or none to keep the old one.
    ChooseShortcut {
        keys: Option<String>,
    },
    ChoosePause {
        pause: Pause,
    },
    /// How fast bots talk that have no speed of their own.
    ChooseSpeed {
        speed: Speed,
    },
    /// How fast the current bot talks, or none to follow everyone's speed.
    ChooseBotSpeed {
        speed: Option<Speed>,
    },
    ChooseTheme {
        theme: Theme,
    },
    /// Off also forgets what the bots had for the user.
    ChooseAlerts {
        alerts: Alerts,
    },
    /// The chat window came to the front, or left it. In front, the user sees the current bot's news.
    Look {
        on: bool,
    },
    SpeakUp {
        on: bool,
    },
    ShowInTray {
        on: bool,
    },
    /// Whether the microphone stays open between recordings.
    KeepReady {
        on: bool,
    },
    Connect,
    #[cfg(feature = "direct")]
    RunWith {
        runner: Runner,
    },
    /// Looks again whether they can run that way.
    #[cfg(feature = "direct")]
    CheckAgents,
    /// Allows what a bot asks for this once, or declines it.
    #[cfg(feature = "direct")]
    Decide {
        thread: String,
        request: String,
        allows: bool,
    },
    NewConversation,
    DismissProblem,
    /// Starts over after the app couldn't start.
    TryAgain,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn faces_in_settings_actions_and_views() {
        let saved = json!({"id":"first", "name":"Max", "job":"", "voice":"Alfie", "color":4});
        let mut bot: Profile = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(json!(bot), saved);
        assert_eq!(bot.appearance(), Appearance { shape: 4, color: 4 });

        let mut make = json!({"do":"make", "name":"Max", "job":"", "voice":""});
        assert!(matches!(serde_json::from_value(make.clone()), Ok(Act::Make { appearance: None, .. })));
        make["appearance"] = json!({"shape":3, "color":9});
        let Act::Make { appearance: Some(chosen), .. } = serde_json::from_value(make).unwrap() else { panic!() };
        let change = json!({"do":"chooseAppearance", "id":"first", "appearance":{"shape":3, "color":9}});
        let Act::ChooseAppearance { appearance, .. } = serde_json::from_value(change).unwrap() else { panic!() };
        assert_eq!(appearance, chosen);
        bot.choose_appearance(appearance);
        let restored = serde_json::from_value(json!(bot)).unwrap();
        let view = json!(View::new(Roster::new(restored)));
        assert_eq!(view["bots"][0]["shape"], 3);
        assert_eq!(view["bots"][0]["color"], 9);
        assert_eq!(Icon::for_bot(&bot, Some(99)), Icon::Picture(99));
        assert_eq!(Icon::for_bot(&bot, None), Icon::Face(appearance));
    }

    #[test]
    fn the_page_chooses_a_theme_and_starts_with_the_systems() {
        let choose = json!({"do":"chooseTheme", "theme":"light"});
        assert_eq!(serde_json::from_value::<Act>(choose).unwrap(), Act::ChooseTheme { theme: Theme::Light });
        let view = json!(View::new(Roster::new(Profile::new("Max", "Alfie"))));
        assert_eq!(view["theme"], "system");
    }

    #[test]
    fn the_page_chooses_speeds_as_numbers() {
        let choose = json!({"do":"chooseSpeed", "speed":1.15});
        assert_eq!(serde_json::from_value::<Act>(choose).unwrap(), Act::ChooseSpeed { speed: Speed::try_from(1.15).unwrap() });
        let follow = json!({"do":"chooseBotSpeed", "speed":null});
        assert_eq!(serde_json::from_value::<Act>(follow).unwrap(), Act::ChooseBotSpeed { speed: None });
        assert!(serde_json::from_value::<Act>(json!({"do":"chooseSpeed", "speed":4})).is_err());
        let mut view = View::new(Roster::new(Profile { speed: Speed::try_from(0.7).ok(), ..Profile::new("Max", "Alfie") }));
        view.speed = Speed::try_from(1.3).unwrap();
        let shown = json!(view);
        assert_eq!((&shown["speed"], &shown["bots"][0]["speed"]), (&json!(1.3), &json!(0.7)));
        assert_eq!(view.speed_of(view.roster.current()), Speed::try_from(0.7).unwrap());
    }

    #[test]
    fn the_page_groups_bots_and_sees_who_is_where() {
        let read = |act: Value| serde_json::from_value::<Act>(act).unwrap();
        let (bot, with, id) = (String::from("chef"), String::from("coach"), String::from("kitchen"));
        let team_up = json!({"do":"teamUp", "bot":"chef", "with":"coach"});
        assert_eq!(read(team_up), Act::TeamUp { bot: bot.clone(), with });
        let move_to = |group: Option<String>| Act::MoveTo { bot: bot.clone(), group };
        assert_eq!(read(json!({"do":"moveTo", "bot":"chef", "group":"kitchen"})), move_to(Some(id.clone())));
        assert_eq!(read(json!({"do":"moveTo", "bot":"chef", "group":null})), move_to(None));
        assert_eq!(read(json!({"do":"makeGroup", "bot":null})), Act::MakeGroup { bot: None });
        let name = String::from("Kitchen");
        assert_eq!(
            read(json!({"do":"renameGroup", "id":"kitchen", "name":"Kitchen"})),
            Act::RenameGroup { id: id.clone(), name }
        );
        assert_eq!(read(json!({"do":"setTeam", "id":"kitchen", "on":true})), Act::SetTeam { id: id.clone(), on: true });
        assert_eq!(read(json!({"do":"removeGroup", "id":"kitchen"})), Act::RemoveGroup { id });

        let (_, chef, coach, mut view) = three();
        view.roster.team_up(&coach, &chef);
        view.roster.current_mut().group = Some("gone".into());
        let (team, shown) = (view.roster.groups()[0].id.clone(), json!(view));
        assert_eq!(shown["groups"], json!([{"id": team, "name": "Chef & Coach", "isTeam": true}]));
        let groups: Vec<_> = shown["bots"].as_array().unwrap().iter().map(|bot| &bot["group"]).collect();
        assert_eq!(groups, [&Value::Null, &json!(team), &json!(team)]);
    }

    /// Max, whom the user talks to, with Chef and Coach.
    fn three() -> (String, String, String, View) {
        let mut roster = Roster::new(Profile::new("Max", "Alfie"));
        let chef = roster.add("Chef", "", None, &[]).id.clone();
        let coach = roster.add("Coach", "", None, &[]).id.clone();
        let view = View::new(roster);
        (view.roster.current().id.clone(), chef, coach, view)
    }

    /// What the page shows for each bot, in order.
    fn marks(view: &View) -> Vec<Value> {
        json!(view)["bots"].as_array().unwrap().iter().map(|bot| bot["attention"].clone()).collect()
    }

    #[test]
    fn a_bot_shows_its_most_pressing_news_until_the_user_reads_it() {
        let (_, chef, _, mut view) = three();
        assert!(view.notice(&chef, Attention::Message));
        assert!(view.notice(&chef, Attention::Question));
        assert!(!view.notice(&chef, Attention::Finished), "a question is more pressing");
        assert!(!view.notice("gone", Attention::Message));
        assert_eq!(marks(&view), [Value::Null, json!("question"), Value::Null]);
        view.read(&chef);
        assert_eq!(marks(&view), vec![Value::Null; 3]);
    }

    #[test]
    fn the_current_bot_is_marked_only_while_the_user_looks_away() {
        let (max, chef, _, mut view) = three();
        view.look(true);
        assert!(!view.notice(&max, Attention::Finished));
        assert!(view.notice(&chef, Attention::Finished));
        view.look(false);
        assert!(view.notice(&max, Attention::Finished));
        assert_eq!(marks(&view), [json!("finished"), json!("finished"), Value::Null]);
        // Coming back reads only the bot they see.
        view.look(true);
        assert_eq!(marks(&view), [Value::Null, json!("finished"), Value::Null]);
    }

    #[test]
    fn during_a_call_the_window_reads_the_chat_it_shows() {
        let (max, chef, coach, mut view) = three();
        view.notice(&max, Attention::Finished);
        view.notice(&chef, Attention::Finished);
        view.glance = Some(Glance { bot: chef.clone(), lines: None });
        assert!(view.look(true));
        assert_eq!(marks(&view), [json!("finished"), Value::Null, Value::Null]);
        // They see one and hear the other.
        assert!(!view.notice(&chef, Attention::Question) && !view.notice(&max, Attention::Question));
        assert!(view.notice(&coach, Attention::Message));
        let shown = json!(view);
        assert_eq!((&shown["current"], &shown["glance"]), (&json!(max), &json!({"bot": chef, "lines": null})));
        let put_through = json!({"do":"putThrough", "id":"chef"});
        assert_eq!(serde_json::from_value::<Act>(put_through).unwrap(), Act::PutThrough { id: "chef".into() });
    }

    #[test]
    fn with_alerts_off_nothing_is_marked_and_what_was_is_forgotten() {
        let (_, chef, coach, mut view) = three();
        view.notice(&chef, Attention::Question);
        view.choose_alerts(Alerts::Off);
        assert!(!view.notice(&coach, Attention::Message));
        assert_eq!((marks(&view), json!(view)["alerts"].clone()), (vec![Value::Null; 3], json!("off")));
        view.choose_alerts(Alerts::Quiet);
        assert!(view.notice(&coach, Attention::Message));
    }

    #[test]
    fn the_bot_hears_what_the_others_have_only_while_alerts_are_on() {
        let (max, chef, coach, mut view) = three();
        view.notice(&max, Attention::Message);
        view.notice(&chef, Attention::Question);
        view.notice(&coach, Attention::Finished);
        let (question, finished) = ("Chef has a question for the user.", "Coach finished something the user hasn't seen.");
        assert_eq!(view.waiting(&max), [question, finished]);
        assert_eq!(view.waiting(&chef), ["Max has a new message for the user.", finished]);
        view.choose_alerts(Alerts::Quiet);
        assert!(view.waiting(&max).is_empty());
    }

    #[test]
    fn the_page_chooses_alerts_and_says_when_the_chat_is_in_front() {
        let choose = json!({"do":"chooseAlerts", "alerts":"quiet"});
        assert_eq!(serde_json::from_value::<Act>(choose).unwrap(), Act::ChooseAlerts { alerts: Alerts::Quiet });
        assert_eq!(serde_json::from_value::<Act>(json!({"do":"look", "on":true})).unwrap(), Act::Look { on: true });
        assert_eq!(json!(three().3)["alerts"], "on");
    }
}
