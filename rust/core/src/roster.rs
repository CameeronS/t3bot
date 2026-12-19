use std::mem;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use uuid::Uuid;

use crate::{rules::Rule, speed::Speed};

/// One of the user's bots: who it is, and the T3 Code thread it thinks in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// What it's for, in the user's words. Empty means anything.
    #[serde(default)]
    pub job: String,
    pub voice: String,
    /// How fast it talks, or none to talk as fast as the app's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<Speed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The machine `thread` is on, as T3 Code here knows it, when the bot's conversation lives on another of the
    /// user's computers. See `sync`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// What its thread was last told about how to behave. See `brain::lesson`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taught: Option<String>,
    /// The thread that was put in T3 Code's Bots group. After that, where it goes is up to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed: Option<String>,
    /// The name and icon T3 Code last got for this bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    /// Which color its own face has, so bots without an icon don't look alike.
    #[serde(default)]
    pub color: usize,
    /// Unset for automatic choices and bots from before the icon picker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<usize>,
    /// The group it's in. Without one, or with one that's gone, it's on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The rules the user set for it, apart from its job. See `rules`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
}

impl Profile {
    pub fn new(name: &str, voice: &str) -> Self {
        Self {
            id: format!("{:X}", Uuid::new_v4().hyphenated()),
            name: name.into(),
            job: String::new(),
            voice: voice.into(),
            speed: None,
            model: None,
            thread: None,
            home: None,
            taught: None,
            placed: None,
            shown: None,
            color: 0,
            shape: None,
            group: None,
            rules: Vec::new(),
        }
    }

    pub fn appearance(&self) -> Appearance {
        Appearance { shape: self.shape.unwrap_or(self.color) % SHAPES, color: self.color % COLORS }
    }

    pub fn choose_appearance(&mut self, appearance: Appearance) {
        self.shape = Some(appearance.shape % SHAPES);
        self.color = appearance.color % COLORS;
    }
}

/// Stable indices in the app's faces.json catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    pub shape: usize,
    pub color: usize,
}

pub const COLORS: usize = 10;
pub const SHAPES: usize = 8;
/// Every computer's first bot has this id, so the first bots of the user's computers are one bot to syncing.
pub const FIRST_ID: &str = "first";
/// The first bot's name until the user names it.
pub const ORIGINAL_NAME: &str = "T3Bot";

/// Bots the user put together in the sidebar. On a team they also know and message each other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub is_team: bool,
}

/// The team a bot is on, as it knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    pub name: String,
    /// The others on it. There's at least one.
    pub mates: Vec<Profile>,
}

/// All the user's bots, and the one they're talking to. There is always at least one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Roster {
    bots: Vec<Profile>,
    current_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<Group>,
}

impl Roster {
    pub fn new(first: Profile) -> Self {
        Self { current_id: first.id.clone(), bots: vec![first], groups: vec![] }
    }

    pub fn bots(&self) -> &[Profile] {
        &self.bots
    }

    pub fn current(&self) -> &Profile {
        self.get(&self.current_id).unwrap_or(&self.bots[0])
    }

    pub fn current_mut(&mut self) -> &mut Profile {
        let index = self.bots.iter().position(|bot| bot.id == self.current_id).unwrap_or(0);
        &mut self.bots[index]
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.bots.iter().find(|bot| bot.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.bots.iter_mut().find(|bot| bot.id == id)
    }

    pub fn others(&self) -> Vec<&Profile> {
        self.bots.iter().filter(|bot| bot.id != self.current_id).collect()
    }

    /// The bot with this name, whatever its case or accents.
    pub fn named(&self, name: &str) -> Option<&Profile> {
        let name = plain(name);
        self.bots.iter().find(|bot| plain(&bot.name) == name)
    }

    pub fn choose(&mut self, id: &str) {
        if self.get(id).is_some() {
            self.current_id = id.into();
        }
    }

    /// Adds a bot that thinks with the same model as the current one, and looks and sounds like none of the others.
    pub fn add(&mut self, name: &str, job: &str, voice: Option<&str>, voices: &[&str]) -> &mut Profile {
        let free = voices.iter().copied().find(|voice| self.bots.iter().all(|bot| bot.voice != *voice));
        let mut new = Profile::new(name, voice.or(free).unwrap_or(&self.current().voice));
        new.job = job.into();
        new.model = self.current().model.clone();
        new.color = (0..COLORS).find(|color| self.bots.iter().all(|bot| bot.color != *color)).unwrap_or(self.bots.len() % COLORS);
        self.bots.push(new);
        self.bots.last_mut().unwrap()
    }

    /// Takes in a bot made on another computer, unless it's here already.
    pub fn adopt(&mut self, bot: Profile) {
        if self.get(&bot.id).is_none() {
            self.bots.push(bot);
        }
    }

    /// The last bot always stays.
    pub fn remove(&mut self, id: &str) {
        if self.bots.len() < 2 {
            return;
        }
        self.bots.retain(|bot| bot.id != id);
        if self.current_id == id {
            self.current_id = self.bots[0].id.clone();
        }
    }

    // MARK: Groups and teams

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group_of(&self, bot: &str) -> Option<&Group> {
        let id = self.get(bot)?.group.as_ref()?;
        self.groups.iter().find(|group| group.id == *id)
    }

    /// The team this bot is on, unless it's the only one there.
    pub fn team_of(&self, bot: &str) -> Option<Team> {
        let group = self.group_of(bot).filter(|group| group.is_team)?;
        let is_mate = |other: &&Profile| other.id != bot && other.group.as_ref() == Some(&group.id);
        let mates: Vec<_> = self.bots.iter().filter(is_mate).cloned().collect();
        (!mates.is_empty()).then(|| Team { name: group.name.clone(), mates })
    }

    /// Puts `bot` on the team `with` is on. Without one, the two of them become a new team.
    pub fn team_up(&mut self, bot: &str, with: &str) {
        let Some((new, host)) = self.get(bot).zip(self.get(with)).filter(|_| bot != with) else { return };
        if let Some(team) = self.group_of(with).filter(|group| group.is_team) {
            let team = team.id.clone();
            return self.move_to(bot, Some(&team));
        }
        let team = self.add_group(format!("{} & {}", host.name, new.name), true);
        self.move_to(with, Some(&team));
        self.move_to(bot, Some(&team));
    }

    /// Puts a bot in this group, or on its own without one.
    pub fn move_to(&mut self, bot: &str, group: Option<&str>) {
        if group.is_some_and(|id| self.groups.iter().all(|group| group.id != id)) {
            return;
        }
        let Some(bot) = self.get_mut(bot) else { return };
        let left = mem::replace(&mut bot.group, group.map(String::from));
        self.drop_empty_team(left.as_deref());
    }

    /// A team goes away with its last bot. A plain group stays until the user removes it. Only for what the user
    /// does here: one that's empty after hearing from another computer may be about to get a bot from a third.
    pub fn drop_empty_team(&mut self, id: Option<&str>) {
        let is_left = self.bots.iter().any(|bot| bot.group.as_deref() == id);
        self.groups.retain(|group| is_left || !group.is_team || Some(group.id.as_str()) != id);
    }

    /// Makes a plain group, with this bot in it if there is one.
    pub fn make_group(&mut self, bot: Option<&str>) {
        let group = self.add_group("New Group".into(), false);
        if let Some(bot) = bot {
            self.move_to(bot, Some(&group));
        }
    }

    fn add_group(&mut self, name: String, is_team: bool) -> String {
        let id = Uuid::new_v4().to_string();
        self.groups.push(Group { id: id.clone(), name, is_team });
        id
    }

    pub fn group_mut(&mut self, id: &str) -> Option<&mut Group> {
        self.groups.iter_mut().find(|group| group.id == id)
    }

    /// Its bots stay, on their own.
    pub fn remove_group(&mut self, id: &str) {
        self.groups.retain(|group| group.id != id);
        for bot in self.bots.iter_mut().filter(|bot| bot.group.as_deref() == Some(id)) {
            bot.group = None;
        }
    }

    /// Takes in the groups as all the user's computers have them.
    pub fn adopt_groups(&mut self, groups: Vec<Group>) {
        self.groups = groups;
    }
}

/// A name without case or accents, the way Foundation compares them. It only takes a letter apart when its
/// base is Latin, Greek or Cyrillic: が isn't か.
pub(crate) fn plain(name: &str) -> String {
    let is_mark = |c: &char| matches!(c.general_category(), GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark);
    let letters = name.nfc().filter(|c| !is_mark(c));
    letters.map(|c| c.nfd().next().filter(|base| *base < '\u{510}').unwrap_or(c)).map(fold).collect()
}

/// Down, up and down again, so that ẞ, ß and SS all end as ss.
fn fold(letter: char) -> String {
    // Its capital is I, but it isn't an i.
    if letter == 'ı' {
        return letter.into();
    }
    letter.to_lowercase().collect::<String>().to_uppercase().to_lowercase()
}
