//! The user's voice: hold-to-talk, dictation into the draft, and calls.

use std::{
    cell::{Cell, RefCell},
    mem,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use jiff::{SignedDuration, Timestamp};
use t3bot_core::{Error, Result, brain::Interruption, manners, tag};
use tokio::{
    sync::{Notify, mpsc as queue, oneshot},
    time::{sleep, timeout, timeout_at},
};

use super::{Bots, Change, answering::Message, elsewhere, mouth::Mouth};
use crate::{
    view::{Pause, Phase},
    voice::{BLOCK, ENOUGH_VOICE, Ears, Heard, Line, RATE, Step, TurnDetector, is_complete, level, words},
};

/// Anything shorter is a key hit by accident, or half of a double tap.
const TOO_SHORT: usize = RATE * 3 / 10;
/// Two minutes is plenty for one turn, and stops a noisy room from going on forever.
const TOO_LONG: usize = RATE * 120;
/// How many quiet seconds end a call.
const QUIET_CALL: u32 = 300;
/// With a microphone that stopped by itself, nobody would ever end the recording.
const LOST: &str = "I lost the microphone. Try again.";

// MARK: The microphone

/// Opens and closes the microphone one after the other on a thread of its own, because that can take a while.
pub struct Microphone {
    asks: mpsc::Sender<Ask>,
    /// The last one, which may be over.
    recording: RefCell<Rc<Recording>>,
    /// When the key was last let go right after it was pressed.
    tapped: Cell<Option<Instant>>,
}

enum Ask {
    Open { is_call: bool, heard: Heard, done: oneshot::Sender<Result<Vec<f32>>> },
    Close,
}

/// One use of the microphone, from before it opens.
struct Recording {
    is_open: Cell<bool>,
    since: Instant,
    /// The key was pressed right after a tap.
    is_second: bool,
    /// How many samples there are since the key was pressed.
    count: Arc<AtomicUsize>,
    /// How many there were when the key was let go, and when that was. It then goes on for a moment.
    let_go: Cell<Option<(usize, Instant)>>,
    changed: Notify,
}

/// What an open microphone hears, until it's closed.
struct Sound {
    recording: Rc<Recording>,
    coming: queue::UnboundedReceiver<Vec<f32>>,
    piece: Vec<f32>,
    /// How many samples are from before the key was pressed.
    before: usize,
}

impl Recording {
    fn new(is_second: bool) -> Rc<Self> {
        Rc::new(Self {
            is_open: Cell::new(false),
            since: Instant::now(),
            is_second,
            count: Arc::default(),
            let_go: Cell::new(None),
            changed: Notify::new(),
        })
    }

    /// The microphone may take a moment to open, so a press counts for as long as either of them says.
    fn is_tap(&self, second: Duration) -> bool {
        self.count.load(SeqCst) <= TOO_SHORT && self.since.elapsed() <= second * 3 / 10
    }
}

impl Sound {
    /// The next tenth of a second. It loses nothing when it's stopped half way.
    async fn next(&mut self) -> Option<Vec<f32>> {
        while self.piece.len() < RATE / 10 {
            let Some(more) = self.coming.recv().await else { break };
            self.piece.extend(more);
        }
        Some(mem::take(&mut self.piece)).filter(|piece| !piece.is_empty())
    }
}

impl Microphone {
    pub fn new(line: Arc<dyn Line>) -> Self {
        let (asks, asked) = mpsc::channel();
        let work = move || {
            for ask in asked {
                match ask {
                    Ask::Open { is_call, heard, done } => _ = done.send(line.listen(is_call, heard).map_err(Error::new)),
                    Ask::Close => line.stop_listening(),
                }
            }
            line.stop_listening();
        };
        thread::Builder::new().name("microphone".into()).spawn(work).expect("a thread for the microphone");
        Self { asks, recording: RefCell::new(Recording::new(false)), tapped: Cell::default() }
    }

    fn now(&self) -> Rc<Recording> {
        self.recording.borrow().clone()
    }

    /// Starts a recording, which `open` then opens the microphone for. They may let go of the key before that.
    fn begin(&self, is_second: bool) -> Rc<Recording> {
        let new = Recording::new(is_second);
        // The line closes the microphone for it by itself.
        self.recording.replace(new.clone()).is_open.set(false);
        new
    }

    async fn open(&self, is_call: bool, recording: Rc<Recording>) -> Result<Sound> {
        let (feed, coming) = queue::unbounded_channel();
        let count = recording.count.clone();
        let heard = move |sound: &[f32]| {
            count.fetch_add(sound.len(), SeqCst);
            _ = feed.send(sound.to_vec());
        };
        let (done, result) = oneshot::channel();
        recording.is_open.set(true);
        _ = self.asks.send(Ask::Open { is_call, heard: Box::new(heard), done });
        match result.await {
            Ok(Ok(piece)) => Ok(Sound { recording, coming, before: piece.len(), piece }),
            Ok(Err(error)) => {
                recording.is_open.set(false);
                Err(error)
            }
            Err(_) => Err(Error::new(LOST)),
        }
    }

    /// Returns whether it was open.
    fn close(&self) -> bool {
        self.now().is_open.replace(false) && self.asks.send(Ask::Close).is_ok()
    }

    /// The recording goes on until the last word is in.
    fn let_go(&self) {
        let now = self.now();
        now.let_go.set(Some((now.count.load(SeqCst), Instant::now())));
        now.changed.notify_one();
    }
}

impl Pause {
    fn seconds(self) -> f64 {
        match self {
            Pause::Short => 0.75,
            Pause::Normal => 1.0,
            Pause::Long => 2.0,
        }
    }
}

async fn make_out(ears: &Arc<dyn Ears>, sound: Vec<f32>) -> Result<String> {
    let ears = ears.clone();
    elsewhere(move || words(&ears, &sound)).await.map_err(Error::new)
}

impl Bots {
    /// Both halves of a conversation by voice, or why that can't be.
    fn ears_and_mouth(&self) -> Result<(Arc<dyn Ears>, Rc<Mouth>)> {
        let state = self.now();
        Ok((state.ears.clone()?, state.mouth.clone()?))
    }

    pub(super) fn close_microphone(&self) {
        if self.now().view.is_locked {
            self.change().view.is_locked = false;
        }
        if self.microphone.close() {
            (self.tell)(Change::Level(None));
        }
    }

    /// Keeps the microphone ready for the next recording, if the user wants that. Mute really lets go of it.
    pub(super) fn keep_ready(&self) {
        let is_wanted = {
            let state = self.now();
            state.view.keeps_ready && state.view.has_microphone && !state.view.is_muted && state.ears.is_ok()
        };
        self.setup.senses.line.stand_by(is_wanted);
    }

    fn show_level(&self, piece: &[f32]) {
        if self.microphone.now().is_open.get() {
            (self.tell)(Change::Level(Some(level(piece))));
        }
    }

    /// Adds what the microphone hears until the recording is over, and closes it then. Returns whether someone
    /// ended it, rather than the microphone.
    async fn record(&self, mut sound: Sound, all: &RefCell<Vec<f32>>, mut heard: impl FnMut(&[f32])) -> bool {
        let recording = sound.recording.clone();
        loop {
            let piece = match recording.let_go.get() {
                None => tokio::select! {
                    piece = sound.next() => piece,
                    () = recording.changed.notified() => continue,
                },
                // The microphone may have gone quiet altogether.
                Some((_, at)) => timeout_at((at + self.setup.second * 7 / 10).into(), sound.next()).await.unwrap_or(None),
            };
            let Some(piece) = piece else { break };
            if recording.let_go.get().is_none() {
                self.show_level(&piece);
            }
            heard(&piece);
            let mut all = all.borrow_mut();
            all.extend(piece);
            if recording.let_go.get().is_some_and(|(count, _)| is_complete(&all, sound.before + count)) {
                break;
            }
        }
        let is_lost = recording.is_open.get() && recording.let_go.get().is_none();
        // Something else may use the microphone by now.
        if recording.is_open.get() {
            self.close_microphone();
        }
        !is_lost
    }

    pub(super) fn has_passed(&self, since: Timestamp, seconds: u32) -> bool {
        Timestamp::now().duration_since(since) > SignedDuration::try_from(self.setup.second * seconds).unwrap()
    }

    // MARK: Hold-to-talk

    /// Records until `send_recording`. In a call it's listening already, so this only makes the bot stop talking.
    pub(super) fn talk(self: &Rc<Self>) {
        if self.now().view.is_locked {
            return self.send_recording();
        }
        let recording = self.microphone.now();
        if self.now().view.phase == Phase::Thinking && recording.is_open.get() && recording.let_go.take().is_some() {
            // They go on before the last recording was over.
            return self.change().view.phase = Phase::Listening;
        }
        let is_call = {
            let state = self.now();
            let (view, is_call) = (&state.view, state.call.is_some());
            let is_recording = view.phase == Phase::Listening && !is_call;
            if !view.is_usable() || view.is_dictating() || is_recording || state.brain.is_none() {
                return;
            }
            is_call
        };
        let (ears, _) = match self.ears_and_mouth() {
            Ok(both) => both,
            Err(why) => return self.change().view.problem = Some(why.to_string()),
        };
        if is_call {
            self.told_everything();
            self.cut_in();
            return self.settle();
        }
        self.cut_in();
        {
            let view = &mut self.change().view;
            (view.phase, view.problem) = (Phase::Listening, None);
        }
        self.get_ready();
        let is_second = self.microphone.tapped.take().is_some_and(|at| at.elapsed() <= self.setup.second * 3 / 10);
        let recording = self.microphone.begin(is_second);
        self.start_turn(async move |this| {
            let (sound, all) = (this.microphone.open(false, recording).await?, RefCell::default());
            if !this.record(sound, &all, |_| ()).await {
                return Err(Error::new(LOST));
            }
            let text = make_out(&ears, all.take()).await?;
            if text.is_empty() {
                this.settle()
            } else {
                this.reply(Message::spoken(text))
            }
            Ok(())
        });
    }

    /// The key was let go. After two taps the recording goes on until the next one.
    pub(super) fn send_recording(self: &Rc<Self>) {
        if !self.now().view.is_recording() {
            return;
        }
        let recording = self.microphone.now();
        if self.now().view.is_locked || !recording.is_tap(self.setup.second) {
            let view = &mut self.change().view;
            (view.phase, view.is_locked) = (Phase::Thinking, false);
            self.microphone.let_go();
        } else if recording.is_second {
            self.change().view.is_locked = true;
        } else {
            self.cancel_recording();
            self.microphone.tapped.set(Some(Instant::now()));
        }
    }

    pub(super) fn cancel_recording(self: &Rc<Self>) {
        if self.now().view.is_recording() {
            self.stop_turn();
            self.close_microphone();
            self.settle();
        }
    }

    /// Stops a reply part way, and remembers how far it got so the brain knows too.
    pub(super) fn cut_in(&self) {
        let heard = self.heard_of_reply();
        {
            let state = &mut *self.change();
            let last = state.view.lines.last_mut();
            match state.view.phase {
                Phase::Thinking
                    if last
                        .as_ref()
                        .is_some_and(|line| line.kind == t3bot_core::brain::Kind::User && state.spoken == Some(line.id)) =>
                {
                    state.interruption = Some(Interruption::StillTalking);
                }
                Phase::Thinking | Phase::Speaking => {
                    if let Some(line) = last.filter(|line| line.kind != t3bot_core::brain::Kind::User && !heard.is_empty())
                        && line.text.len() > heard.len()
                        && line.text.starts_with(&heard)
                    {
                        line.text = format!("{heard} …");
                    }
                    state.interruption = Some(Interruption::TalkedOver { heard });
                }
                _ => {}
            }
        }
        self.interrupt();
    }

    pub(super) fn heard_of_reply(&self) -> String {
        self.now().mouth.as_ref().map(|mouth| mouth.heard_of_reply()).unwrap_or_default()
    }

    pub(super) fn say_aloud(&self, words: &str) {
        if let Ok(mouth) = &self.now().mouth {
            mouth.say(words);
        }
    }

    /// Waits until the bot is done talking.
    pub(super) async fn finish_talking(&self) {
        let mouth = self.now().mouth.clone();
        if let Ok(mouth) = mouth {
            mouth.finish().await;
        }
    }

    /// The user's words with the bots they called by name tagged, as they would be when typed.
    pub(super) fn tag(&self, words: &str) -> String {
        let names: Vec<_> = self.now().view.roster.bots().iter().map(|bot| bot.name.clone()).collect();
        tag::from_speech(words, &names.iter().map(String::as_str).collect::<Vec<_>>())
    }

    // MARK: Dictation

    /// The chat's microphone only edits the draft. In particular, letting go of the hotkey must never send it.
    pub(super) fn start_dictation(self: &Rc<Self>) {
        if !self.now().view.can_dictate() {
            return;
        }
        let ears = self.now().ears.clone();
        let ears = match ears {
            Ok(ears) => ears,
            Err(why) => return self.change().view.problem = Some(why.to_string()),
        };
        {
            let view = &mut self.change().view;
            view.phase = Phase::Dictating;
            (view.draft.problem, view.draft.dictation) = (None, Some(String::new()));
        }
        let recording = self.microphone.begin(false);
        self.start_turn(async move |this| {
            match this.microphone.open(false, recording).await {
                Ok(sound) => {
                    let result = this.take_down(sound, ears).await;
                    this.accept(result);
                }
                Err(error) => {
                    let draft = &mut this.change().view.draft;
                    (draft.problem, draft.dictation) = (Some(error.to_string()), None);
                }
            }
            this.settle();
            Ok(())
        });
    }

    /// Shows the words so far in the draft, and returns all of them once the microphone closes.
    async fn take_down(&self, sound: Sound, ears: Arc<dyn Ears>) -> Result<String> {
        let (all, is_new) = (RefCell::new(vec![]), Cell::new(false));
        let record = self.record(sound, &all, |piece| is_new.set(is_new.get() || level(piece) > 0.05));
        let preview = async {
            loop {
                sleep(self.setup.second * 17 / 20).await;
                if !is_new.replace(false) {
                    continue;
                }
                let so_far = all.borrow().clone();
                if let Ok(words) = make_out(&ears, so_far).await
                    && !words.is_empty()
                {
                    let words = self.tag(&words);
                    self.change().view.draft.dictation = Some(words);
                }
            }
        };
        tokio::select! {
            // A microphone that's gone ends it too, and then there's still everything up to there.
            _ = record => {}
            () = preview => {}
        }
        self.change().view.phase = Phase::Transcribing;
        let all = all.take();
        if all.len() <= TOO_SHORT { Ok(String::new()) } else { make_out(&ears, all).await.map(|words| self.tag(&words)) }
    }

    /// Adds the words to the draft, or the last preview when that's all there is.
    fn accept(&self, result: Result<String>) {
        let draft = &mut self.change().view.draft;
        let preview = draft.dictation.take().unwrap_or_default();
        let words = match result {
            Ok(words) if !words.is_empty() => words,
            result => {
                draft.problem = Some(match result {
                    _ if !preview.is_empty() => "I couldn’t finish transcribing. Check the preview before sending.".into(),
                    Err(error) => error.to_string(),
                    Ok(_) => "I didn’t hear any words. Try dictating again.".into(),
                });
                preview
            }
        };
        if !words.is_empty() {
            if draft.text.ends_with(|last: char| !last.is_whitespace()) {
                draft.text.push(' ');
            }
            draft.text += &words;
            draft.revision += 1;
        }
    }

    pub(super) fn finish_dictation(&self) {
        if self.now().view.phase == Phase::Dictating {
            self.change().view.phase = Phase::Transcribing;
            self.microphone.let_go();
        }
    }

    pub(super) fn cancel_dictation(self: &Rc<Self>) {
        if self.now().view.is_dictating() {
            self.discard_dictation();
            self.settle();
        }
    }

    pub(super) fn discard_dictation(&self) {
        self.stop_turn();
        self.close_microphone();
        self.change().view.draft.dictation = None;
    }

    // MARK: Calls

    pub(super) fn set_hands_free(self: &Rc<Self>, on: bool) {
        {
            let state = self.now();
            if state.view.is_dictating() || state.brain.is_none() || on == state.view.is_hands_free {
                return;
            }
        }
        if let Err(why) = self.ears_and_mouth() {
            return self.change().view.problem = Some(why.to_string());
        }
        {
            let view = &mut self.change().view;
            (view.is_hands_free, view.is_muted) = (on, false);
        }
        self.keep_ready();
        let is_listening = self.now().view.phase == Phase::Listening;
        if on {
            self.get_ready();
            // A recording under way makes way for the call.
            if is_listening {
                self.interrupt();
            }
            self.take_call();
        } else {
            self.leave_call();
            if is_listening {
                self.settle();
            }
        }
    }

    pub(super) fn hang_up(self: &Rc<Self>) {
        if !self.now().view.is_hands_free {
            return;
        }
        if matches!(self.now().view.phase, Phase::Thinking | Phase::Speaking) {
            self.stop();
        }
        self.set_hands_free(false);
    }

    /// Mute lets go of the microphone and of what they were saying. The bot can go on talking.
    pub(super) fn toggle_mute(self: &Rc<Self>) {
        if !self.now().view.is_hands_free {
            return;
        }
        let is_muted = !self.now().view.is_muted;
        self.change().view.is_muted = is_muted;
        // Unmuted, the call has the microphone, and standing by can wait for its end.
        if is_muted {
            self.keep_ready();
        }
        self.leave_call();
        if !is_muted {
            return self.take_call();
        }
        // The call goes on, and so does the time until it ends by itself.
        let this = self.clone();
        let call = self.spawn(async move {
            let since = Timestamp::now();
            while !this.has_passed(since, QUIET_CALL) {
                sleep(this.setup.second).await;
            }
            this.end_quiet_call();
        });
        self.state.borrow_mut().call = Some(call);
        self.speak_up_when_quiet();
    }

    fn take_call(self: &Rc<Self>) {
        let this = self.clone();
        let call = self.spawn(async move {
            if let Err(error) = this.listen().await {
                this.fail(error);
            }
        });
        self.state.borrow_mut().call = Some(call);
    }

    /// Stops listening, but not what the bot is doing.
    pub(super) fn leave_call(&self) {
        {
            let state = &mut *self.change();
            if let Some(call) = state.call.take() {
                call.abort();
            }
            state.view.is_hearing_speech = false;
        }
        self.close_microphone();
        if let Ok(mouth) = &self.now().mouth {
            mouth.set_low(false);
        }
    }

    fn end_quiet_call(self: &Rc<Self>) {
        self.change().view.problem = Some("I turned hands-free off after five quiet minutes.".into());
        self.set_hands_free(false);
    }

    /// Listens for as long as the call goes on, also while the bot thinks and talks.
    async fn listen(self: &Rc<Self>) -> Result<()> {
        let (ears, mouth) = self.ears_and_mouth()?;
        let mut sound = self.microphone.open(true, self.microphone.begin(false)).await?;
        if matches!(self.now().view.phase, Phase::Ready | Phase::Listening) {
            self.settle();
        }
        let start = ears.clone();
        let mut turns = elsewhere(move || TurnDetector::new(start.sense())).await;
        let mut words = Words { ears, mouth, text: String::new(), is_sure: false, overlap: 0.0, usual: 0.25 };
        let (mut last_heard, mut unread) = (Timestamp::now(), 0);
        // How much voice it takes before the next check.
        let mut check_at = ENOUGH_VOICE;
        loop {
            // A lost microphone is silent until there's another one, and the call still has to end by itself.
            let piece = match timeout(self.setup.second, sound.next()).await {
                Ok(piece) => piece.ok_or_else(|| Error::new(LOST))?,
                Err(_) => vec![],
            };
            if !piece.is_empty() {
                self.show_level(&piece);
            }
            turns.push(&piece);
            unread += piece.len();
            while unread >= BLOCK {
                unread -= BLOCK;
                let step;
                (turns, step) = elsewhere(move || {
                    let step = turns.next();
                    (turns, step)
                })
                .await;
                let Some(step) = step else { break };
                if step == Step::Started {
                    (check_at, words.overlap) = (ENOUGH_VOICE, 0.0);
                }
                if words.mouth.is_talking() {
                    words.overlap = turns.voice;
                }
                match step {
                    Step::Silence => {}
                    Step::Started | Step::Talking => {
                        if !self.is_faint(&turns, &words) {
                            words.mouth.set_low(true);
                        }
                        // Keep checking, until it's clear that they mean it.
                        if !words.is_sure && turns.silence == 0.0 && turns.voice >= check_at {
                            check_at = turns.voice + 0.9;
                            words.is_sure = !self.understand(&turns, &words).await?.is_empty();
                        }
                    }
                    Step::Paused => {
                        words.text = self.understand(&turns, &words).await?;
                        if words.text.is_empty() { self.forget(&mut turns, &mut words) } else { words.is_sure = true }
                    }
                }
                if words.is_sure && !self.now().view.is_hearing_speech {
                    last_heard = Timestamp::now();
                    if matches!(self.now().view.phase, Phase::Loading(_)) {
                        self.forget(&mut turns, &mut words);
                        continue;
                    }
                    self.cut_in();
                    {
                        let view = &mut self.change().view;
                        (view.phase, view.problem, view.is_hearing_speech) = (Phase::Listening, None, true);
                    }
                    self.get_ready();
                }
                // Wait longer when they stopped in the middle of a sentence.
                let extra = if manners::sounds_unfinished(&words.text) { 1.0 } else { 0.0 };
                let is_done = turns.silence >= self.now().view.pause.seconds() + extra;
                let is_too_long = turns.turn.len() > TOO_LONG;
                if words.is_sure && turns.is_talking && (is_done || is_too_long) {
                    if is_too_long {
                        words.text = self.understand(&turns, &words).await?;
                    }
                    let said = mem::take(&mut words.text);
                    if !said.is_empty() {
                        words.usual = turns.loudness;
                    }
                    self.forget(&mut turns, &mut words);
                    if said.is_empty() { self.settle() } else { self.reply(Message::spoken(said)) }
                }
            }
            let is_quiet = self.now().view.phase == Phase::Listening && !turns.is_talking;
            if is_quiet && self.has_passed(last_heard, QUIET_CALL) {
                self.end_quiet_call();
                return Ok(());
            }
        }
    }

    /// While the bot thinks or talks, only a voice about as loud as the last person's can cut in. A TV across the
    /// room is quieter, and what leaks through of the bot's own voice is far quieter still. A yes from the TV must
    /// not delete anything either.
    fn is_faint(&self, turns: &TurnDetector, words: &Words) -> bool {
        let is_busy = words.mouth.is_talking() || self.now().view.phase == Phase::Thinking || self.now().deletion.is_some();
        is_busy && turns.loudness < (words.usual * 0.7).max(0.08)
    }

    fn forget(&self, turns: &mut TurnDetector, words: &mut Words) {
        turns.reset();
        words.text.clear();
        words.is_sure = false;
        self.change().view.is_hearing_speech = false;
        words.mouth.set_low(false);
    }

    /// Words from someone other than the bot. While it talks, they also have to be worth stopping for.
    async fn understand(&self, turns: &TurnDetector, so_far: &Words) -> Result<String> {
        if self.is_faint(turns, so_far) {
            return Ok(String::new());
        }
        let (heard, mouth) = (make_out(&so_far.ears, turns.turn.clone()).await?, &so_far.mouth);
        // Once the bot is quiet, a voice is a person, even if they repeat what it just said.
        let is_itself = turns.voice - so_far.overlap < ENOUGH_VOICE && manners::is_echo(&heard, &mouth.recent_words());
        let is_ignored = is_itself || mouth.is_talking() && !manners::is_cutting_in(&heard);
        Ok(if is_ignored { String::new() } else { heard })
    }
}

/// What someone is saying in a call.
struct Words {
    ears: Arc<dyn Ears>,
    mouth: Rc<Mouth>,
    text: String,
    /// Whether it's really someone talking to the bot.
    is_sure: bool,
    /// How much of their voice came while the bot talked.
    overlap: f32,
    /// How loud the last person to say something was.
    usual: f32,
}
