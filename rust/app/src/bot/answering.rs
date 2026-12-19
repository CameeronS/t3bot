//! The user's words, the bot's answers, and whatever it brings up by itself.

use std::{pin::pin, rc::Rc, time::Duration};

use t3bot_core::{
    Error, Result,
    brain::{Context, Ending, Event, Input, Interruption, Kind, NOT_FOR_ME, Outcome},
    deletion::{self, Deletion},
    place::COMPUTER,
    roster::Profile,
    speed::Speed,
};
use tokio::{sync::mpsc, time::sleep};

use super::{Bots, Change, ORIGINAL_NAME, ordering::Undelivered};
use crate::view::{Attention, Phase, Picture};

/// How long an answer waits for the latest from the machines.
const PATIENCE: Duration = Duration::from_millis(400);

/// What the user typed or said.
pub struct Message {
    text: String,
    input: Input,
    /// The same images, for the screen.
    pictures: Vec<Picture>,
    /// The bot whose draft it was.
    drafted_for: String,
}

impl Message {
    pub fn spoken(text: String) -> Self {
        Self { text, input: Input::Spoken, pictures: vec![], drafted_for: String::new() }
    }

    fn is_spoken(&self) -> bool {
        self.input == Input::Spoken
    }
}

impl Bots {
    pub(super) fn submit(self: &Rc<Self>) {
        let message = {
            let state = &mut *self.change();
            let takes_images = state.brain.as_ref().is_some_and(|brain| brain.can().images);
            let (bot, view) = (state.current().to_string(), &mut state.view);
            if !view.can_submit() || !view.draft.can_send() || state.brain.is_none() {
                return;
            }
            if !view.draft.images.is_empty() {
                if !takes_images {
                    view.problem = Some("Connect to T3 Code in Settings to send images.".into());
                    return;
                }
                if view.contact.as_ref().is_some_and(|contact| contact.thread.environment.is_some()) {
                    view.problem = Some(format!("T3 Code can only send images to threads on this {COMPUTER}."));
                    return;
                }
                // The bot gets them first, and T3 Code doesn't take them to another machine.
                if view.roster.current().home.is_some() {
                    let name = &view.roster.current().name;
                    view.problem =
                        Some(format!("T3 Code can only send images to threads on this {COMPUTER}, and {name} lives on another."));
                    return;
                }
            }
            view.draft.is_sending = true;
            let pictures = view.draft.images.clone();
            let kept = self.shown.images.lock().unwrap();
            let images = pictures.iter().filter_map(|picture| kept.get(&picture.id).cloned()).collect();
            Message { text: view.draft.text.trim().into(), input: Input::Typed(images), pictures, drafted_for: bot }
        };
        self.reply(message);
    }

    pub(super) fn reply(self: &Rc<Self>, mut message: Message) {
        if message.is_spoken() {
            message.text = self.tag(&message.text);
        }
        if self.answer(&message) {
            return;
        }
        self.call_off_deletion("The user didn't say yes.");
        {
            let view = &mut self.change().view;
            (view.phase, view.problem) = (Phase::Thinking, None);
        }
        if message.is_spoken() {
            (self.tell)(Change::Heard);
        }
        self.start_turn(async move |this| {
            let result = this.converse(&mut message).await;
            if let Err(error) = result {
                let current = this.now().current().to_string();
                let error = this.explain(&current, error);
                if message.is_spoken() {
                    return Err(error);
                }
                let state = &mut *this.change();
                if let Some(draft) = state.draft_of(&message.drafted_for) {
                    draft.is_sending = false;
                }
                state.view.problem = Some(error.to_string());
            } else {
                this.finish_talking().await;
            }
            this.settle();
            Ok(())
        });
    }

    async fn converse(self: &Rc<Self>, message: &mut Message) -> Result<()> {
        // They answered before the last bot had put them through.
        let next = {
            let state = self.now();
            state.put_through.clone().filter(|id| id != state.current() && state.view.roster.get(id).is_some())
        };
        if let Some(id) = next {
            let brain = self.choose(&id)?;
            self.recall(&id, &brain).await;
        }
        let (brain, speaker, voice, others, team, waiting, contact, overview, undelivered, interruption) = {
            let state = &mut *self.state.borrow_mut();
            (state.exchanges, state.has_retried) = (0, false);
            let speaker = state.view.roster.current().clone();
            // So "a bit faster" goes on from where it is.
            let voice = match state.view.speed_of(&speaker) {
                Speed::NORMAL => speaker.voice.clone(),
                speed => format!("{}, at {speed}× speed", speaker.voice),
            };
            let others: Vec<Profile> = state.view.roster.others().into_iter().cloned().collect();
            let team = state.view.roster.team_of(&speaker.id);
            let waiting = state.view.waiting(&speaker.id);
            let failed = state.undelivered.extract_if(.., |order| order.to == speaker.id);
            let failed: Vec<String> = failed.map(|order| order.why).collect();
            let brain = state.brain.clone().ok_or_else(|| Error::new("That bot is gone."))?;
            let interruption = state.interruption.take();
            if message.is_spoken() {
                if interruption == Some(Interruption::StillTalking)
                    && let Some(before) = state.view.lines.pop()
                {
                    message.text = format!("{} {}", before.text, message.text);
                }
                state.spoken = Some(state.add_line(Kind::User, &message.text, vec![]));
                // After a long break they've likely forgotten whom they were talking to.
                if self.has_passed(state.last_passed_on, 15 * 60) {
                    state.view.contact = None;
                }
            }
            let (contact, overview) = (state.view.contact.clone(), state.overview.clone());
            (brain, speaker, voice, others, team, waiting, contact, overview, failed, interruption)
        };
        self.changed.notify_one();
        let message = &*message;
        let aloud = message.is_spoken() || self.now().view.is_hands_free;
        let Message { text, input, .. } = message;
        let ask = async |events: mpsc::UnboundedSender<Event>| {
            let report = match &overview {
                Some(overview) => overview.report(PATIENCE).await,
                None => None,
            };
            let others: Vec<&Profile> = others.iter().collect();
            let context = Context {
                overview: None,
                talking_to: contact.as_ref(),
                name: Some(speaker.name.as_str()).filter(|name| *name != ORIGINAL_NAME),
                voice: Some(&voice),
                others: &others,
                team: team.as_ref(),
                undelivered: &undelivered,
                waiting: &waiting,
                interruption,
            };
            let informed = Context { overview: report.as_ref(), ..context.clone() };
            match brain.ask(text, input, informed, |event| _ = events.send(event)).await {
                Err(Error::SignedOut) => {
                    self.sign_out();
                    if !input.images().is_empty() {
                        return Err(Error::new("Reconnect to T3 Code in Settings to send images."));
                    }
                    brain.ask(text, input, context, |event| _ = events.send(event)).await
                }
                outcome => outcome,
            }
        };
        let outcome = self.say(aloud, Some(message), || (), ask).await?;
        // Bots rarely say (back), so one that answers for itself has the user back. They may have picked another
        // thread while it was thinking.
        if outcome.is_for_bot() {
            let thread = contact.map(|contact| contact.thread);
            self.change().view.contact.take_if(|now| Some(&now.thread) == thread.as_ref());
        }
        // Cutting in on the bot now must not stop a message half way.
        self.see_through(self.carry_out(outcome.orders, outcome.began, &speaker.id, &brain, input.clone(), aloud)).await;
        self.wake(&speaker.id, &brain).await
    }

    /// Shows and speaks each sentence of the brain's reply as soon as it is written. `unasked` is for what the user didn't just
    /// ask about, and runs once they've been told.
    async fn say(
        &self, aloud: bool, message: Option<&Message>, unasked: impl FnOnce(),
        ask: impl AsyncFnOnce(mpsc::UnboundedSender<Event>) -> Result<Outcome>,
    ) -> Result<Outcome> {
        // The user may move on to another bot while this one answers.
        let speaker = self.now().current().to_string();
        let (feed, mut events) = mpsc::unbounded_channel();
        let mut unasked = Some(unasked);
        let mut tell = || {
            if let Some(unasked) = unasked.take() {
                unasked();
            }
        };
        if let Ok(mouth) = &self.now().mouth {
            mouth.start_reply();
        }
        let show = async {
            let mut answer = None;
            // They already know they were heard, so only speak up about a wait that's truly long.
            let mut long_wait = pin!(sleep(self.setup.second * 6));
            let mut is_waiting = aloud && message.is_some();
            loop {
                let event = tokio::select! {
                    biased;
                    event = events.recv() => event,
                    () = &mut long_wait, if is_waiting => {
                        is_waiting = false;
                        self.say_aloud("Still on it.");
                        continue;
                    }
                };
                is_waiting = false;
                let Some(event) = event else { break };
                match event {
                    Event::Submitted => {
                        let Some(message) = message else { continue };
                        let state = &mut *self.change();
                        state.add_line(Kind::User, &message.text, message.pictures.clone());
                        if let Some(draft) = state.draft_of(&message.drafted_for) {
                            draft.clear();
                        }
                    }
                    Event::Sentence(sentence) if message.is_some() && sentence.starts_with(NOT_FOR_ME) => {
                        if message.is_some_and(Message::is_spoken) {
                            let state = &mut *self.change();
                            let said = state.spoken;
                            state.view.lines.retain(|line| Some(line.id) != said);
                        }
                        break;
                    }
                    Event::Sentence(sentence) => {
                        {
                            let state = &mut *self.change();
                            if aloud {
                                state.view.phase = Phase::Speaking;
                            }
                            match state.view.lines.iter_mut().find(|line| Some(line.id) == answer) {
                                Some(line) => line.text += &format!(" {sentence}"),
                                None => answer = Some(state.add_line(Kind::Reply, &sentence, vec![])),
                            }
                        }
                        // It's out now, so being interrupted doesn't bring it up again.
                        tell();
                        if aloud {
                            self.say_aloud(&sentence);
                        }
                    }
                    Event::PassingOn => {}
                    Event::Asking => {
                        let request = "I need your OK in T3Bot's window before I can carry on.";
                        if aloud {
                            self.say_aloud(request)
                        } else {
                            self.change().view.problem = Some(request.into())
                        }
                        self.notice(&speaker, Attention::Question);
                    }
                }
            }
            answer
        };
        let (outcome, answer) = tokio::join!(ask(feed), show);
        let outcome = outcome?;
        let wrote = !outcome.display.is_empty();
        if self.now().current() == speaker {
            let state = &mut *self.change();
            let mut rows = outcome.display.iter();
            if let Some(line) = state.view.lines.iter_mut().find(|line| Some(line.id) == answer) {
                if let Some(first) = rows.next() {
                    line.text.clone_from(&first.text);
                    line.kind.clone_from(&first.kind);
                } else {
                    state.view.lines.retain(|line| Some(line.id) != answer);
                }
            }
            for row in rows {
                state.add_line(row.kind.clone(), &row.text, vec![]);
            }
        }
        match outcome.ending {
            Ending::Finished | Ending::Working => {}
            Ending::Asking => {
                let request = "I need your answer in T3 Code before I can carry on.";
                if aloud { self.say_aloud(request) } else { self.change().view.problem = Some(request.into()) }
            }
            Ending::Stopped => {
                let place = if self.now().is_direct() { "" } else { " Its thread in T3 Code says why." };
                return Err(Error::new(format!("The brain stopped before it finished.{place}")));
            }
        }
        if outcome.ending == Ending::Asking {
            self.notice(&speaker, Attention::Question);
        } else if wrote {
            self.notice(&speaker, Attention::Message);
        }
        tell();
        Ok(outcome)
    }

    // MARK: Stopping

    pub(super) fn stop(self: &Rc<Self>) {
        if self.now().brain.is_none() {
            return;
        }
        #[cfg(feature = "direct")]
        {
            let state = self.now();
            if state.is_direct()
                && let (Some(direct), Some(thread)) = (&state.direct, state.brain.as_ref().and_then(|brain| brain.thread()))
            {
                direct.interrupt(&thread.id);
            }
        }
        // They asked for quiet and can read it, so don't start over.
        self.told_everything();
        self.cut_in();
        {
            // Whatever comes next is a new thought.
            let state = &mut *self.state.borrow_mut();
            if state.interruption == Some(Interruption::StillTalking) {
                state.interruption = Some(Interruption::TalkedOver { heard: String::new() });
            }
        }
        self.settle();
    }

    pub(super) fn interrupt(&self) {
        if self.now().view.is_dictating() {
            self.discard_dictation();
        }
        self.stop_turn();
        let mouth = self.now().mouth.clone().ok();
        // Until the bot is done talking, they may not know what they'd be saying yes to.
        let is_busy = matches!(self.now().view.phase, Phase::Thinking | Phase::Speaking);
        if is_busy || mouth.as_ref().is_some_and(|mouth| mouth.is_talking()) {
            self.call_off_deletion("The user cut in.");
        }
        // News or an answer they talked over before it made a sound comes up again later.
        self.told(!self.heard_of_reply().is_empty());
        if self.now().call.is_none() {
            self.close_microphone();
        }
        if let Some(mouth) = mouth {
            mouth.stop();
        }
        let state = &mut *self.change();
        state.view.is_hearing_speech = false;
        state.all_drafts().for_each(|draft| draft.is_sending = false);
    }

    fn told(&self, heard: bool) {
        let state = &mut *self.state.borrow_mut();
        state.news.stopped(heard);
        state.answers.stopped(heard);
    }

    pub(super) fn told_everything(&self) {
        self.told(true);
    }

    /// Nothing is going on: wait for the user, or bring up what has been waiting for them.
    pub(super) fn settle(self: &Rc<Self>) {
        {
            let state = &mut *self.change();
            state.view.is_hearing_speech = false;
            state.view.phase = if state.call.is_some() { Phase::Listening } else { Phase::Ready };
        }
        let glanced = {
            let view = &mut self.change().view;
            view.glance.take_if(|_| !view.is_hands_free)
        };
        if let Some(glance) = glanced {
            // The call is over, so from now on they talk to the bot they see. Why it ended is still news.
            let problem = self.now().view.problem.clone();
            self.switch_to(&glance.bot);
            self.change().view.problem = problem;
            return;
        }
        // Anything else said now could make their yes mean something else.
        if self.now().deletion.is_some() {
            return self.wait_for_answer();
        }
        let next = self.change().put_through.take();
        if let Some(id) = next
            && self.now().view.roster.get(&id).is_some_and(|_| id != self.now().current())
        {
            return self.switch_to(&id);
        }
        let (can_retry, has_answer, has_news) = {
            let state = self.now();
            let is_failed = |order: &Undelivered| order.to == state.current() && order.can_retry;
            (
                !state.has_retried && state.undelivered.iter().any(is_failed),
                state.answers.waiting().iter().any(|answer| answer.to == state.current()),
                !state.news.waiting().is_empty(),
            )
        };
        if can_retry {
            self.retry();
        } else if has_answer {
            self.pass_on_answer();
        } else if has_news {
            self.announce();
        }
    }

    // MARK: Deleting when asked

    pub(super) fn set_deletion(&self, deletion: Option<Deletion>) {
        let state = &mut *self.state.borrow_mut();
        state.deletion = deletion;
        if let Some(waiting) = state.waiting_for_answer.take() {
            waiting.abort();
        }
    }

    /// Says something in the app's own words, such as the question whether to delete these bots.
    pub(super) fn ask_about(&self, asked: Deletion, sentences: &[String], aloud: bool) {
        self.set_deletion(Some(asked));
        self.change().add_line(Kind::Reply, &sentences.join(" "), vec![]);
        if aloud {
            self.change().view.phase = Phase::Speaking;
            sentences.iter().for_each(|sentence| self.say_aloud(sentence));
        }
    }

    /// A yes long after the question is probably about something else.
    fn wait_for_answer(self: &Rc<Self>) {
        if self.now().waiting_for_answer.is_some() {
            return;
        }
        let this = self.clone();
        let waiting = self.spawn(async move {
            sleep(this.setup.second * 30).await;
            // They may be answering right now.
            while !this.is_quiet() {
                sleep(this.setup.second).await;
            }
            this.call_off_deletion("The user didn't answer.");
            this.settle();
        });
        self.state.borrow_mut().waiting_for_answer = Some(waiting);
    }

    pub(super) fn call_off_deletion(&self, reason: &str) {
        let asked = self.now().deletion.clone();
        if let Some(asked) = asked {
            self.set_deletion(None);
            self.report(&asked, reason);
        }
    }

    pub(super) fn report(&self, asked: &Deletion, reason: &str) {
        let why = format!("Deleting {} wasn't carried out. {reason}", asked.names());
        let order = Undelivered { to: asked.speaker.clone(), why, can_retry: false, input: Input::Spoken, aloud: false };
        self.state.borrow_mut().undelivered.push(order);
    }

    /// Takes the user's words when they answer the question, and returns whether they did.
    fn answer(self: &Rc<Self>, message: &Message) -> bool {
        let asked = {
            let state = self.now();
            state.deletion.clone().filter(|asked| asked.speaker == state.current() && message.pictures.is_empty())
        };
        let Some(asked) = asked else { return false };
        let answer = asked.answer(&message.text);
        if answer == deletion::Answer::Other {
            return false;
        }
        let aloud = {
            let state = &mut *self.change();
            (state.view.phase, state.view.problem) = (Phase::Thinking, None);
            let line = state.add_line(Kind::User, &message.text, vec![]);
            if message.is_spoken() {
                state.spoken = Some(line);
            } else {
                state.view.draft.clear();
            }
            message.is_spoken() || state.view.is_hands_free
        };
        self.start_turn(async move |this| {
            if let Ok(mouth) = &this.now().mouth {
                mouth.start_reply();
            }
            let is_yes = answer == deletion::Answer::Yes;
            let names = asked.names();
            let words =
                if is_yes { format!("Okay, deleting {names}.") } else { format!("Please say yes if I should delete {names}.") };
            this.ask_about(asked.clone(), &[words], aloud);
            // They can still stop it while the bot says so.
            this.finish_talking().await;
            if is_yes {
                this.set_deletion(None);
                asked.bots.iter().for_each(|bot| this.delete(&bot.id));
            }
            this.settle();
            Ok(())
        });
        true
    }

    // MARK: Speaking up

    /// Whether neither the user nor the bot is doing anything.
    pub(super) fn is_quiet(&self) -> bool {
        let state = self.now();
        let is_on_the_line = state.view.phase == Phase::Listening && state.call.is_some();
        state.view.phase == Phase::Ready || is_on_the_line && !state.view.is_hearing_speech
    }

    /// Never talk over someone. News waits until they and the bot are done.
    pub(super) fn speak_up_when_quiet(self: &Rc<Self>) {
        if self.is_quiet() {
            self.settle();
        }
    }

    fn announce(self: &Rc<Self>) {
        let item = self.now().news.waiting().first().cloned();
        let Some((brain, item)) = self.now().brain.clone().zip(item) else { return };
        self.change().view.phase = Phase::Thinking;
        let current = self.now().current().to_string();
        self.notice(&current, if item.needs_answer { Attention::Question } else { Attention::Finished });
        self.start_turn(async move |this| {
            let aloud = this.now().view.speaks_up && this.now().mouth.is_ok();
            let written = || this.state.borrow_mut().news.written(aloud, |_| true);
            let ask = async |events: mpsc::UnboundedSender<Event>| brain.announce(&item, |event| _ = events.send(event)).await;
            if let Err(error) = this.say(aloud, None, written, ask).await {
                this.state.borrow_mut().news.remove_all(|_| true);
                return Err(error);
            }
            this.finish_talking().await;
            this.told_everything();
            this.settle();
            Ok(())
        });
    }

    fn pass_on_answer(self: &Rc<Self>) {
        let (speaker, brain, answer) = {
            let state = self.now();
            let answer = state.answers.waiting().iter().find(|answer| answer.to == state.current());
            let Some((brain, answer)) = state.brain.clone().zip(answer) else { return };
            (answer.to.clone(), brain, (answer.text.clone(), answer.from.clone(), answer.heard, answer.aloud))
        };
        self.change().view.phase = Phase::Thinking;
        self.start_turn(async move |this| {
            let (text, from, heard, aloud) = answer;
            let written = || this.state.borrow_mut().answers.written(aloud, |answer| answer.to == speaker);
            let ask = async |events: mpsc::UnboundedSender<Event>| {
                brain.hear(&text, &from, heard, |event| _ = events.send(event)).await
            };
            match this.say(aloud, None, written, ask).await {
                Ok(outcome) => {
                    this.see_through(this.carry_out(outcome.orders, outcome.began, &speaker, &brain, Input::Spoken, aloud)).await;
                    this.finish_talking().await;
                    this.told_everything();
                    this.settle();
                    Ok(())
                }
                Err(error) => {
                    // Drop it, or a lasting fault would bring it up forever.
                    this.state.borrow_mut().answers.remove_all(|answer| answer.to == speaker);
                    Err(error)
                }
            }
        });
    }

    /// Tells the bot which of its orders didn't work, and carries out what it does instead.
    fn retry(self: &Rc<Self>) {
        let (speaker, brain, failed) = {
            let state = &mut *self.change();
            let Some(brain) = state.brain.clone() else { return };
            let speaker = state.current().to_string();
            let failed = state.undelivered.extract_if(.., |order| order.to == speaker && order.can_retry);
            let failed: Vec<_> = failed.collect();
            (state.has_retried, state.view.phase) = (true, Phase::Thinking);
            (speaker, brain, failed)
        };
        self.start_turn(async move |this| {
            let why: Vec<_> = failed.iter().map(|order| order.why.clone()).collect();
            let ask = async |events: mpsc::UnboundedSender<Event>| brain.report(&why, |event| _ = events.send(event)).await;
            let aloud = failed.iter().any(|order| order.aloud);
            let outcome = this.say(aloud, None, || (), ask).await?;
            // It's still the same request, so images go with whatever it sends now.
            let input = failed.into_iter().next().map(|order| order.input).unwrap_or_default();
            this.see_through(this.carry_out(outcome.orders, outcome.began, &speaker, &brain, input, aloud)).await;
            this.finish_talking().await;
            this.settle();
            Ok(())
        });
    }
}
