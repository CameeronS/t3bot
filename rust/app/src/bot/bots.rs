//! The user's bots: making, changing and deleting them, and how they look in T3 Code.

use std::{mem, path::PathBuf, rc::Rc, sync::Arc};

use jiff::{SignedDuration, Timestamp};
use t3bot_core::{
    Error, Result,
    brain::{Brain, Heard},
    client::ThreadState,
    connection::T3Connection,
    label::{self, Label},
    lean_workspace,
    orders::ThreadRef,
    roster::{Appearance, Profile, Roster},
    shelf::Shelf,
    watcher::Watcher,
};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use super::{Bots, elsewhere, icon, settings::write_whole};

/// Archives what `leftovers` found.
pub(super) async fn put_away(connection: &T3Connection, (threads, project): (Vec<String>, Option<PathBuf>)) -> Result<()> {
    for thread in threads {
        connection.organize(&thread, "archive").await?;
    }
    match project {
        Some(folder) => Shelf::new(connection.clone(), "", GROUP_NAME).put_away(&folder).await,
        None => Ok(()),
    }
}
use crate::view::{Glance, Icon, Line, Phase};

const GROUP_NAME: &str = "Bots";
/// How many threads keep their label.
const MOST_LABELS: usize = 200;
/// How far another computer's clock may be off.
const CLOCKS: SignedDuration = SignedDuration::from_mins(1);

/// Brackets would end an order early, and a very long name wouldn't fit anywhere. Empty when nothing is left.
pub fn tidy(name: &str) -> String {
    let parts = name.split(|c: char| c.is_whitespace() || "()[]:\"“”".contains(c)).filter(|part| !part.is_empty());
    let words = parts.collect::<Vec<_>>().join(" ");
    words.graphemes(true).take(30).collect::<String>().trim().into()
}

impl Bots {
    pub(super) fn edit(&self, id: &str, change: impl FnOnce(&mut Profile)) {
        {
            let mut state = self.change();
            let Some(bot) = state.view.roster.get_mut(id) else { return };
            let before = bot.clone();
            change(bot);
            if *bot == before {
                return;
            }
        }
        self.save();
    }

    /// Changes who is with whom.
    pub(super) fn regroup(&self, change: impl FnOnce(&mut Roster)) {
        {
            let roster = &mut self.change().view.roster;
            let before = roster.clone();
            change(roster);
            if *roster == before {
                return;
            }
        }
        self.save();
    }

    pub(super) fn brain_of(&self, bot: &Profile) -> Result<Brain> {
        let state = &mut *self.state.borrow_mut();
        if let Some(known) = state.brains.get(&bot.id) {
            return Ok(known.clone());
        }
        let found = state.provider().zip(state.model_for(bot).cloned());
        let (client, model) = found.ok_or_else(|| Error::new(format!("I can't find a brain for {}.", bot.name)))?;
        let folder = self.setup.folder(&bot.id);
        lean_workspace::prepare(&folder, &self.setup.home).map_err(|error| Error::new(error.to_string()))?;
        // A bot that moved talks on its home computer. One whose home has no thread for it yet waits for that,
        // rather than start a conversation here that would only be put away. Any other talks here, in the thread it
        // has or a new one, as its home may never tell: it may be gone, or have an older T3Bot.
        let (thread, elsewhere) = match (&bot.home, state.ledger.home(&bot.id)) {
            (Some(environment), _) => (bot.thread.clone(), Some(Some(environment.clone()))),
            _ if state.is_direct() => (bot.thread.clone(), None),
            (None, Some(machine)) if bot.thread.is_none() && state.ledger.tells_homes(machine) => (None, Some(None)),
            _ => (bot.thread.clone(), None),
        };
        #[cfg(feature = "direct")]
        if state.is_direct()
            && let Some(direct) = &state.direct
        {
            direct.handoff(&folder, &model.provider, state.parked.source(state.view.agents.runner, &bot.id));
        }
        let mut new = Brain::new(client, model, thread, bot.taught.clone(), &bot.name, &bot.job, folder);
        if let Some(environment) = elsewhere {
            new = new.elsewhere(environment);
        }
        state.brains.insert(bot.id.clone(), new.clone());
        Ok(new)
    }

    /// Makes a bot and returns its id, or nothing when there's already one with that name.
    pub(super) fn make(&self, name: &str, job: &str, voice: Option<&str>, appearance: Option<Appearance>) -> Option<String> {
        let name = tidy(name);
        let id = {
            let view = &mut self.change().view;
            if name.is_empty() || view.roster.named(&name).is_some() {
                return None;
            }
            // Ogres and pirates are fun to pick, but not to get by surprise.
            let everyday = view.voices.iter().map(String::as_str).filter(|voice| !voice.contains(' ') && *voice != "Azgorath");
            let bot = view.roster.add(&name, job.trim(), voice, &everyday.collect::<Vec<_>>());
            if let Some(appearance) = appearance {
                bot.choose_appearance(appearance);
            }
            bot.id.clone()
        };
        self.save();
        Some(id)
    }

    pub(super) fn say_taken(&self, name: &str) {
        if !tidy(name).is_empty() {
            self.change().view.problem = Some(format!("You already have a bot called {name}."));
        }
    }

    /// Shows a bot's chat. During a call that's all it does, and the user goes on talking to the bot on the line.
    pub(super) fn open_chat(self: &Rc<Self>, id: &str) {
        if !self.now().view.is_hands_free {
            return self.switch_to(id);
        }
        {
            let view = &mut self.change().view;
            if view.roster.get(id).is_none() || view.shown().id == id {
                return;
            }
            view.glance = (view.roster.current().id != id).then(|| Glance { bot: id.into(), lines: None });
            view.read(id);
        }
        self.save();
        self.look_again();
    }

    /// Shows what's in the other chat that's open during a call now. The bot isn't told, so it can't answer.
    pub(super) fn look_again(self: &Rc<Self>) {
        let Some(glance) = self.now().view.glance.clone() else { return };
        let Some(bot) = self.now().view.roster.get(&glance.bot).cloned() else { return };
        let this = self.clone();
        self.spawn(async move {
            let mut lines = match this.brain_of(&bot) {
                Ok(brain) => this.history(&brain).await,
                Err(_) => vec![],
            };
            let state = &mut *this.change();
            // The bot itself only hears of these once the user talks to it.
            for answer in state.answers.waiting().iter().filter(|answer| answer.to == bot.id) {
                state.last_line += 1;
                let what = match answer.heard {
                    Heard::Answer => " answered",
                    Heard::Conversation => "’s conversation",
                };
                let text = format!("{}{what}: “{}”", answer.from, answer.text);
                lines.push(Line {
                    id: state.last_line,
                    created_at: None,
                    kind: t3bot_core::brain::Kind::Note,
                    text,
                    images: vec![],
                    image_count: 0,
                });
            }
            state.view.show_lines(&bot.id, lines);
        });
    }

    /// Puts the user through to another bot, along with the call if there is one. It stays quiet: the window shows
    /// who they've got.
    pub(super) fn switch_to(self: &Rc<Self>, id: &str) {
        let name = {
            let state = self.now();
            let Some(next) = state.view.roster.get(id).filter(|_| state.brain.is_some() && id != state.current()) else { return };
            next.name.clone()
        };
        self.interrupt();
        self.change().view.phase = Phase::Loading(format!("Getting {name}…"));
        let (id, brain) = (id.to_string(), self.choose(id));
        self.start_turn(async move |this| {
            this.recall(&id, &brain?).await;
            this.settle();
            Ok(())
        });
    }

    /// Makes this the current bot. All at once, so the name, draft and conversation always belong together. The
    /// conversation itself comes with `recall`.
    pub(super) fn choose(self: &Rc<Self>, id: &str) -> Result<Brain> {
        let next = self.now().view.roster.get(id).cloned().ok_or_else(|| Error::new("That bot is gone."))?;
        let brain = self.brain_of(&next)?;
        self.call_off_deletion("The user moved on to another bot.");
        {
            let state = &mut *self.change();
            let (draft, contact) = state.drafts.remove(id).unwrap_or_default();
            let old = state.current().to_string();
            let draft = mem::replace(&mut state.view.draft, draft);
            let before = mem::replace(&mut state.view.contact, contact);
            // Remember which thread a draft is for, but don't go back to one without a draft.
            let destination = before.filter(|_| !draft.is_empty() || draft.is_importing);
            state.drafts.insert(old, (draft, destination));
            (state.interruption, state.put_through, state.view.problem) = (None, None, None);
            state.view.glance = None;
            state.view.roster.choose(id);
            state.view.read(id);
            state.tune();
            (state.brain, state.view.lines) = (Some(brain.clone()), vec![]);
            if let Some(model) = state.model_for(&next).map(|model| model.id()) {
                state.choose_model(model);
            }
        }
        self.save();
        Ok(brain)
    }

    /// Shows what was said before. Finishes even when the turn that asked for it is stopped.
    pub(super) async fn recall(self: &Rc<Self>, id: &str, brain: &Brain) {
        let (this, id, brain) = (self.clone(), id.to_string(), brain.clone());
        self.see_through(async move {
            let before = this.history(&brain).await;
            this.change().view.show_lines(&id, before);
            // A new bot takes a few seconds to start thinking, so begin right away.
            let waking = this.clone();
            this.spawn(async move {
                if let Err(error @ (Error::Unreachable(_) | Error::Closed(_))) = waking.wake(&id, &brain).await
                    && waking.now().current() == id
                {
                    waking.change().view.problem = Some(waking.explain(&id, error).to_string());
                }
            });
        })
        .await;
    }

    pub(super) fn delete(self: &Rc<Self>, id: &str) {
        if self.now().view.roster.bots().len() < 2 || self.now().view.roster.get(id).is_none() {
            return;
        }
        // No other bot takes over the call.
        if id == self.now().current() {
            self.hang_up();
        }
        let other = {
            let state = self.now();
            state.view.roster.others().first().filter(|_| id == state.current()).map(|bot| bot.id.clone())
        };
        if let Some(other) = other {
            self.switch_to(&other);
        }
        // It's still there while the app is starting, and then it can't go.
        let Some(bot) = self.now().view.roster.get(id).filter(|bot| bot.id != self.now().current()).cloned() else { return };
        // A bot whose home is another computer is that one's to put away, apart from what it had here before.
        let is_home = self.away(id).is_none();
        let leftovers = if is_home { (vec![], None) } else { self.leftovers(&bot) };
        // Without a thread there's nothing to put away.
        let known = self.now().brains.get(id).cloned().filter(|_| is_home);
        let old = known.or_else(|| bot.thread.as_ref().filter(|_| is_home).and_then(|_| self.brain_of(&bot).ok()));
        let connection = {
            let state = &mut *self.change();
            state.brains.remove(id);
            state.put_through.take_if(|next| next == id);
            state.answers.remove_all(|answer| answer.to == id);
            state.undelivered.retain(|order| order.to != id);
            state.view.roster.remove(id);
            // When it was deleted on another computer, that one has seen to its team.
            if state.ledger.card(id).is_none_or(|card| card.deleted.is_none()) {
                state.view.roster.drop_empty_team(bot.group.as_deref());
            }
            state.view.glance.take_if(|glance| glance.bot == id);
            state.view.read(id);
            state.view.icons.retain(|(bot, _)| bot != id);
            state.drafts.remove(id);
            state.connection()
        };
        self.shown.icons.lock().unwrap().remove(id);
        _ = std::fs::remove_file(self.setup.icon(id));
        self.save();
        let (this, id) = (self.clone(), id.to_string());
        self.spawn(async move {
            if let Some(old) = old {
                old.forget_conversation().await;
            }
            let _turn = this.shelf.lock().await;
            let folder = this.setup.folder(&id);
            let Some(connection) = connection else { return };
            if !is_home {
                _ = put_away(&connection, leftovers).await;
            } else if folder != this.setup.folder(super::FIRST_ID) {
                _ = Shelf::new(connection, "", GROUP_NAME).put_away(&folder).await;
            }
        });
    }

    pub(super) fn rename(self: &Rc<Self>, id: &str, name: &str) {
        let name = tidy(name);
        if name.is_empty() {
            return;
        }
        if self.now().view.roster.named(&name).is_some_and(|other| other.id != id) {
            return self.say_taken(&name);
        }
        self.edit(id, |bot| bot.name = name);
        self.shelve(id);
    }

    /// Has the bot read its instructions again, now with another job.
    pub(super) fn change_job(self: &Rc<Self>, id: &str, job: &str) {
        let job = job.trim().to_string();
        let Some(bot) = self.now().view.roster.get(id).filter(|bot| bot.job != job).cloned() else { return };
        self.edit(id, |bot| bot.job = job.clone());
        let here = self.now().brain.clone().filter(|_| id == self.now().current() && self.now().view.is_usable());
        let Some(brain) = here else {
            // It hears about it the next time the user talks to it.
            if let Some(brain) = self.now().brains.get(id) {
                brain.change_job(&job, false);
            }
            return;
        };
        self.interrupt();
        self.change().view.phase = Phase::Loading(format!("Telling {}…", bot.name));
        brain.change_job(&job, false);
        self.start_turn(async move |this| {
            this.wake(&bot.id, &brain).await?;
            this.settle();
            Ok(())
        });
    }

    pub(super) fn new_conversation(self: &Rc<Self>) {
        // They'd lose the one they're talking in while they look at another.
        let Some(brain) = self.now().brain.clone().filter(|_| self.now().view.glance.is_none()) else { return };
        let current = self.now().current().to_string();
        if let Some(home) = self.away(&current) {
            let name = self.now().view.roster.current().name.clone();
            self.change().view.problem = Some(format!("{name}'s conversation lives on {home}, so start a new one there."));
            return;
        }
        self.set_deletion(None);
        self.interrupt();
        let id = {
            let state = &mut *self.change();
            (state.view.contact, state.view.problem, state.view.lines) = (None, None, vec![]);
            state.view.phase = Phase::Loading("Starting a new conversation…".into());
            // Nothing of the old conversation belongs in the new one.
            let id = state.current().to_string();
            #[cfg(feature = "direct")]
            if state.is_direct() {
                state.parked.forget_source(state.view.agents.runner, &id);
                if let (Some(direct), Some(model)) = (&state.direct, state.model_for(state.view.roster.current())) {
                    direct.handoff(&self.setup.folder(&id), &model.provider, None);
                }
            }
            (state.interruption, state.put_through) = (None, None);
            *state.restarts.entry(id.clone()).or_default() += 1;
            state.answers.remove_all(|answer| answer.to == id);
            state.undelivered.retain(|order| order.to != id);
            id
        };
        self.start_turn(async move |this| {
            let bots = this.clone();
            let start = async move {
                brain.forget_conversation().await;
                bots.wake(&id, &brain).await
            };
            this.see_through(start).await?;
            this.settle();
            Ok(())
        });
    }

    // MARK: Icons

    pub(super) fn choose_icon(self: &Rc<Self>, bot: String, file: PathBuf) {
        let this = self.clone();
        self.spawn(async move {
            match icon::get(&file.to_string_lossy(), &[this.setup.folder(super::FIRST_ID)]).await {
                Ok(icon) => this.set_icon(Some(icon), &bot),
                Err(error) => this.change().view.problem = Some(error.to_string()),
            }
        });
    }

    pub(super) fn set_icon(self: &Rc<Self>, new: Option<Vec<u8>>, id: &str) {
        if self.now().view.roster.get(id).is_none() {
            return;
        }
        let file = self.setup.icon(id);
        if let Some(new) = &new {
            if let Err(error) = write_whole(&file, new) {
                self.change().view.problem = Some(error.to_string());
                return;
            }
        } else {
            _ = std::fs::remove_file(file);
        }
        self.change().view.icons.retain(|(bot, _)| bot != id);
        self.shown.icons.lock().unwrap().remove(id);
        if let Some(new) = new {
            self.change().view.icons.push((id.into(), icon::mark(&new).into()));
            self.shown.icons.lock().unwrap().insert(id.into(), new.into());
        }
        self.save();
        self.shelve(id);
    }

    // MARK: T3 Code

    pub(super) fn shelve_all(self: &Rc<Self>) {
        let ids: Vec<_> = self.now().view.roster.bots().iter().map(|bot| bot.id.clone()).collect();
        ids.iter().for_each(|id| self.shelve(id));
    }

    /// Shows the bot in T3 Code under its own name and face, in the group with the others. It's only for looks,
    /// so when it fails it waits until the next time.
    pub(super) fn shelve(self: &Rc<Self>, id: &str) {
        if self.now().is_direct() {
            return;
        }
        // Where its conversation is, its home computer shows it.
        let thread = self.now().view.roster.get(id).filter(|bot| bot.home.is_none()).and_then(|bot| bot.thread.clone());
        let Some((connection, thread)) = self.now().connection().zip(thread) else { return };
        let (this, id) = (self.clone(), id.to_string());
        self.spawn(async move {
            let _turn = this.shelf.lock().await;
            if let Err(error) = this.tidy_up(&id, connection, &thread).await {
                this.state.borrow_mut().looks.remove(&id);
                eprintln!("T3Bot couldn't tidy up a bot in T3 Code: {error}");
            }
        });
    }

    async fn tidy_up(&self, id: &str, connection: T3Connection, thread: &str) -> Result<()> {
        // It may have moved to its home computer while this waited, and then its thread here was put away.
        let bot = self.now().view.roster.get(id).cloned();
        let Some(bot) = bot.filter(|bot| bot.home.is_none() && bot.thread.as_deref() == Some(thread)) else { return Ok(()) };
        let known = self.now().group.clone();
        let group = known.unwrap_or_else(|| {
            let new = Uuid::new_v4().to_string();
            self.state.borrow_mut().group = Some(new.clone());
            self.save();
            new
        });
        let shelf = Shelf::new(connection, &group, GROUP_NAME);
        if bot.placed.as_deref() != Some(thread) {
            shelf.place(thread).await?;
            self.edit(id, |bot| bot.placed = Some(thread.into()));
        }
        // Drawing the face is quick, but not worth doing after every reply.
        let icon = self.shown.icons.lock().unwrap().get(id).cloned();
        let face = Icon::for_bot(&bot, icon.as_deref().map(icon::mark).map(u64::from));
        let look = format!("{thread} {} {face:?}", bot.name);
        if self.state.borrow_mut().looks.insert(id.into(), look.clone()) == Some(look) {
            return Ok(());
        }
        let folder = self.setup.folder(id);
        let (drawn, place) = (bot.clone(), folder.clone());
        let face = elsewhere(move || icon::save_face(&drawn, icon.as_deref(), &place)).await?;
        let shown = format!("{thread} {} {face}", bot.name);
        if bot.shown.as_ref() == Some(&shown) {
            return Ok(());
        }
        shelf.label(&folder, &bot.name, &face).await?;
        shelf.rename(thread, &bot.name).await?;
        self.edit(id, |bot| bot.shown = Some(shown));
        Ok(())
    }

    /// Puts threads the bots just started with the rest of their project. Only looks a little way back, so the
    /// user can put them somewhere else later.
    pub(super) fn file_work(self: &Rc<Self>) {
        let found = self.now().connection().zip(self.now().group.clone());
        let Some((connection, group)) = found else { return };
        let names: Vec<_> = self.now().view.roster.bots().iter().map(|bot| bot.name.clone()).collect();
        let this = self.clone();
        self.spawn(async move {
            let _turn = this.shelf.lock().await;
            let now = Timestamp::now();
            let since = this.now().filed_until.max(now - SignedDuration::from_mins(15));
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            match Shelf::new(connection, &group, GROUP_NAME).file_work(since, &names).await {
                Ok(()) => this.state.borrow_mut().filed_until = now,
                Err(error) => eprintln!("T3Bot couldn't file a new thread in T3 Code: {error}"),
            }
        });
    }

    /// Remembers that this bot started a thread, when it did so in the turn that began then, and says so in its title.
    /// Not a thread the user made, or one from before, which a bot may be asked to watch too.
    pub(super) fn sign(self: &Rc<Self>, thread: &ThreadRef, found: &ThreadState, bot: &str, began: Timestamp) {
        let made = found.created_at.as_ref().and_then(|at| at.parse::<Timestamp>().ok());
        let is_new = made.is_some_and(|made| began.duration_since(made) <= CLOCKS);
        let is_known = self.now().labels.iter().any(|label| label.thread == *thread);
        if found.created_by.as_deref() != Some("agent") || !is_new || is_known {
            return;
        }
        let new = Label { thread: thread.clone(), bot: bot.into() };
        {
            let labels = &mut self.state.borrow_mut().labels;
            labels.push(new.clone());
            labels.drain(..labels.len().saturating_sub(MOST_LABELS));
        }
        self.save();
        self.label(vec![new]);
    }

    /// Puts the labels of these threads on their titles. Like `shelve`, it's only for looks.
    pub(super) fn label(self: &Rc<Self>, labels: Vec<Label>) {
        let Some(connection) = self.now().connection().filter(|_| !labels.is_empty()) else { return };
        let this = self.clone();
        self.spawn(async move {
            let _turn = this.shelf.lock().await;
            let shelf = Shelf::new(connection, "", GROUP_NAME);
            for Label { thread, bot } in labels {
                let title = |title: &str| label::put_on(title, &bot, &this.now().labels_known());
                if let Err(error) = shelf.retitle(&thread, title).await {
                    eprintln!("T3Bot couldn't label a thread in T3 Code: {error}");
                }
            }
        });
    }

    // MARK: Other computers

    /// What the user calls the computer a bot's conversation is on, when that's another one: where it moved, or
    /// where it will as soon as that computer has a thread for it. A bot whose home doesn't tell of its
    /// conversations stays here.
    pub(super) fn away(&self, bot: &str) -> Option<String> {
        let state = self.now();
        if state.is_direct() {
            return None;
        }
        let here = state.view.roster.get(bot);
        let machine = state.ledger.home(bot).filter(|_| !state.ledger.may_claim(here));
        let has_moved = here.is_some_and(|bot| bot.home.is_some());
        let is_away = has_moved || machine.is_some_and(|machine| state.ledger.tells_homes(machine));
        is_away.then(|| machine.and_then(|machine| state.ledger.label(machine)).unwrap_or("another computer").into())
    }

    /// Puts trouble with a bot's home computer in plain words.
    pub(super) fn explain(&self, bot: &str, error: Error) -> Error {
        let (name, has_moved) = match self.now().view.roster.get(bot) {
            Some(bot) => (bot.name.clone(), bot.home.is_some()),
            None => ("This bot".into(), false),
        };
        let home = || self.away(bot).unwrap_or("another computer".into());
        match error {
            Error::Unreachable(_) => {
                Error::Unreachable(format!("{name} lives on {home}, which isn't reachable right now.", home = home()))
            }
            Error::Closed(_) => {
                // Its new conversation, if there is one, comes with the next look at the other computers.
                self.sync_wanted.notify_one();
                Error::Closed(if has_moved {
                    format!("{name}'s conversation on {home} was closed. I'll pick up the new one in a moment.", home = home())
                } else {
                    format!("{name}'s conversation is on {home}. I'll pick it up in a moment.", home = home())
                })
            }
            error => error,
        }
    }

    /// What T3Bot made here for a bot before it knew its conversation is on another computer: its threads, and
    /// the project of its folder. Nothing else, as the rest isn't T3Bot's.
    pub(super) fn leftovers(&self, bot: &Profile) -> (Vec<String>, Option<PathBuf>) {
        if bot.home.is_some() {
            return (vec![], None);
        }
        let mut threads: Vec<String> = [&bot.thread, &bot.placed].into_iter().flatten().cloned().collect();
        threads.dedup();
        // The first bot's folder is the brain that's every computer's own.
        let has_project = bot.id != super::FIRST_ID && (!threads.is_empty() || bot.shown.is_some());
        (threads, has_project.then(|| self.setup.folder(&bot.id)))
    }

    // MARK: Threads

    pub(super) fn watch_threads(&self, brain: Brain) {
        if self.now().watcher.is_some() {
            return;
        }
        let saved = self.now().watches.as_ref().map(|watches| watches.to_string());
        let (eyes, later) = (brain.clone(), self.later.clone());
        let heard = self.later.clone();
        let watcher = Watcher::new(
            saved.as_deref().map(str::as_bytes),
            Arc::new(move |thread: ThreadRef| {
                let eyes = eyes.clone();
                Box::pin(async move { eyes.look(&thread).await })
            }),
            Arc::new(move |watches| {
                let Some(jobs) = later.upgrade() else { return };
                _ = jobs.send(Box::new(move |bots| {
                    bots.state.borrow_mut().watches = serde_json::from_slice(&watches).ok();
                    bots.save();
                }));
            }),
            Arc::new(move |news| {
                if let Some(jobs) = heard.upgrade() {
                    _ = jobs.send(Box::new(move |bots| {
                        bots.state.borrow_mut().news.add(news);
                        bots.speak_up_when_quiet();
                    }));
                }
                Box::pin(std::future::ready(()))
            }),
        );
        watcher.start();
        self.state.borrow_mut().watcher = Some((watcher, brain));
    }

    pub(super) fn keep_an_eye_on(&self, thread: ThreadRef) {
        if let Some((watcher, _)) = &self.now().watcher {
            watcher.add(thread);
        }
    }
}
