//! A whole call with the real ears and voice, in real time and without a sound. Another voice plays the user.

use std::{
    collections::VecDeque,
    env,
    sync::{MutexGuard, Weak},
    thread,
};

use futures_util::FutureExt;

use super::*;
use crate::voice::{Ears, Heard, Line, RATE, Voice, line::resampler::Resampler};

const TICK: Duration = Duration::from_millis(50);

/// A line that goes nowhere but takes as long as a real one.
#[derive(Clone, Default)]
struct Room(Arc<Mutex<Air>>);

#[derive(Default)]
struct Air {
    /// What the microphone is about to hear.
    coming: VecDeque<f32>,
    listener: Option<Heard>,
    /// What the speakers still have to play: how many seconds of which sentence.
    playing: VecDeque<(f64, usize)>,
    reached: Option<usize>,
    noise: u32,
}

impl Air {
    fn pass(&mut self) {
        let mut left = TICK.as_secs_f64();
        while let Some((seconds, sentence)) = self.playing.front_mut() {
            self.reached = Some(*sentence);
            if *seconds > left {
                *seconds -= left;
                break;
            }
            left -= *seconds;
            self.playing.pop_front();
        }
        let sound: Vec<_> = (0..RATE / 20).map(|_| self.coming.pop_front().unwrap_or_else(|| self.hiss() * 0.001)).collect();
        if let Some(heard) = &mut self.listener {
            heard(&sound);
        }
    }

    /// A little noise, from -1 to 1.
    fn hiss(&mut self) -> f32 {
        self.noise = self.noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

impl Room {
    fn new() -> Self {
        let room = Self::default();
        let air: Weak<Mutex<Air>> = Arc::downgrade(&room.0);
        thread::spawn(move || {
            let mut next = Instant::now();
            while let Some(air) = air.upgrade() {
                air.lock().unwrap().pass();
                drop(air);
                next += TICK;
                thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        room
    }

    fn air(&self) -> MutexGuard<'_, Air> {
        self.0.lock().unwrap()
    }
}

impl Line for Room {
    fn listen(&self, _is_call: bool, heard: Heard) -> Result<Vec<f32>, String> {
        self.air().listener = Some(heard);
        Ok(vec![])
    }

    fn stand_by(&self, _is_on: bool) {}

    fn stop_listening(&self) {
        self.air().listener = None;
    }

    fn play(&self, sound: &[f32], rate: u32, sentence: usize) {
        self.air().playing.push_back((sound.len() as f64 / f64::from(rate), sentence));
    }

    fn stop_playing(&self) {
        self.air().playing.clear();
    }

    fn set_low(&self, _is_low: bool) {}

    fn is_playing(&self) -> bool {
        !self.air().playing.is_empty()
    }

    fn reached(&self) -> Option<usize> {
        self.air().reached
    }
}

struct Rehearsal {
    world: World,
    room: Room,
    voice: Arc<dyn Voice>,
    /// What the user is going to say, made beforehand so they never have to wait for their own voice.
    lines: HashMap<&'static str, Vec<f32>>,
    start: Instant,
    failed: Mutex<Vec<String>>,
}

impl Rehearsal {
    fn note(&self, what: &str) {
        println!("{:6.2}  {what}", self.start.elapsed().as_secs_f64());
    }

    fn check(&self, what: &str, is_true: bool) {
        self.note(&format!("{}  {what}", if is_true { "PASS" } else { "FAIL" }));
        if !is_true {
            self.failed.lock().unwrap().push(what.into());
        }
    }

    /// This voice saying this, the way the microphone would hear it.
    fn render(&self, words: &str, voice: &str) -> Vec<f32> {
        let mut sound = vec![];
        let add = &mut |piece: &[f32]| {
            sound.extend(piece);
            true
        };
        tokio::task::block_in_place(|| self.voice.speak(words, voice, add)).unwrap();
        Resampler::new(self.voice.rate(), RATE as u32).all(&sound)
    }

    async fn hear(&self, sound: Vec<f32>) {
        self.room.air().coming.extend(sound);
        self.until("the last of it", || self.room.air().coming.is_empty()).await;
    }

    async fn say(&self, words: &str) {
        self.note(&format!("> saying “{words}”"));
        self.hear(self.lines[words].clone()).await;
    }

    async fn until(&self, what: &str, is_true: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_true() {
            let view = self.world.view();
            assert!(start.elapsed() < Duration::from_secs(40), "{what}: {:?} {:?} {:?}", view.phase, texts(&view), view.problem);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn is_talking(&self) -> bool {
        self.room.is_playing() && self.world.view().phase == Phase::Speaking
    }

    async fn quiet(&self) {
        let is_done = |view: View| matches!(view.phase, Phase::Ready | Phase::Listening) && !view.is_hearing_speech;
        self.until("quiet", || is_done(self.world.view()) && !self.room.is_playing()).await;
    }

    /// Waits for a reply to the user's last words, and returns both.
    async fn reply(&self, before: usize) -> (String, String) {
        let is_there = |view: View| {
            view.lines.len() >= before + 2 && view.lines.last().is_some_and(|line| line.kind != t3bot_core::brain::Kind::User)
        };
        self.until("a reply", || is_there(self.world.view())).await;
        let view = self.world.view();
        let (said, answer) = (&view.lines[view.lines.len() - 2].text, last(&view));
        self.note(&format!("you: {said}"));
        self.note(&format!("bot: {answer}"));
        (said.to_lowercase(), answer.into())
    }
}

const LINES: [&str; 11] = [
    "What is two plus two?",
    "Please remember the milk.",
    "Tell me a story about a lighthouse.",
    "Okay. Yeah.",
    "Wait, stop. What is two plus two?",
    "How many projects do I have on",
    "this Mac?",
    "Ask me if you should count them.",
    "Yes, count my projects now.",
    "What's the capital of France?",
    "And of Spain too?",
];
const STORY: &str = "Old Marta kept the lighthouse on a rock so small that the gulls had to take turns.";

/// What T3 Code says, as far as it can make out the user.
fn script(_: &str, message: &str) -> Reply {
    let words = message.split("\n\n").next().unwrap_or_default().to_lowercase();
    let has = |part: &str| words.contains(part);
    match () {
        () if has("lighthouse") => done(&format!(
            "{STORY} Every evening she climbed ninety steps and lit the lamp. One winter a storm cracked the great lens. She \
             had no spare glass, only a drawer full of old spoons. So she polished every one of them and hung them around the \
             flame. The light went out over the water in a hundred little pieces."
        )),
        () if has("ask me") => done("Should I count your projects now?"),
        () if has("yes") => done("You have three projects."),
        () if has("mac") => done("There are two on this one."),
        () if has("spain") => done("Paris, and Madrid."),
        () if has("france") => running(""),
        () if has("plus") => done("That makes four."),
        () => done("I didn't get that."),
    }
}

/// The models stay in the folder `T3BOT_MODELS`, or in a temporary one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the real ears and voice, which are a big download, and takes a few minutes"]
async fn a_call_with_the_real_ears_and_voice() {
    let models = env::var_os("T3BOT_MODELS").map_or_else(|| env::temp_dir().join("t3bot-models"), PathBuf::from);
    println!("The models are in {}.", models.display());
    let real = Senses::real();
    let (voice, ears) = tokio::task::block_in_place(|| {
        let voice: Arc<dyn Voice> = (real.load_voice)(&models).expect("a voice");
        let ears: Arc<dyn Ears> = (real.load_ears)(&models, &|_| ()).expect("ears");
        (voice, ears)
    });
    let room = Room::new();
    let mut world = World::new(script).await;
    let bots_voice = voice.clone();
    world.open_with(Senses {
        elevenlabs: None,
        line: Arc::new(room.clone()),
        may_listen: || async { true }.boxed_local(),
        load_voice: Arc::new(move |_| Ok(bots_voice.clone())),
        load_ears: Arc::new(move |_, _| Ok(ears.clone())),
    });
    world.wait("the start", View::can_submit).await;
    let lines = HashMap::new();
    let mut it = Rehearsal { world, room, voice, lines, start: Instant::now(), failed: Mutex::default() };
    it.lines = LINES.map(|line| (line, it.render(line, "Alfie"))).into();
    let echo = it.render(STORY, "Harper");
    it.note("the user knows their lines");
    let count = || it.world.view().lines.len();

    it.world.act(Act::Talk);
    it.until("the microphone", || it.room.air().listener.is_some()).await;
    it.say("What is two plus two?").await;
    it.world.act(Act::SendRecording);
    let (said, answer) = it.reply(0).await;
    it.check("holding the hotkey gets an answer", said.contains("plus") && answer.contains("four"));
    it.quiet().await;

    it.world.act(Act::StartDictation);
    it.until("the microphone", || it.room.air().listener.is_some()).await;
    it.say("Please remember the milk.").await;
    let preview = |view: View| view.draft.dictation.is_some_and(|words| words.to_lowercase().contains("remember"));
    it.until("a preview", || preview(it.world.view())).await;
    it.world.act(Act::FinishDictation);
    it.quiet().await;
    let draft = it.world.view().draft;
    it.check(&format!("dictation gets into the draft: {}", draft.text), draft.text.to_lowercase().contains("milk"));

    it.world.act(Act::StartCall);
    it.world.wait("the call", |view| view.phase == Phase::Listening).await;
    let before = count();
    it.say("Tell me a story about a lighthouse.").await;
    it.until("the story", || it.is_talking()).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    it.say("Okay. Yeah.").await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    it.check("a nod doesn't stop it", it.is_talking() && count() == before + 2);

    // A real microphone lets through a scrap like this now and then.
    for scrap in echo.chunks(9_600).take(3) {
        it.hear(scrap.iter().map(|it| it * 0.15).chain([0.0; 12_000]).collect()).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    it.check("its own echo doesn't stop it", it.is_talking() && count() == before + 2);

    let (asked, before) = (Instant::now(), count());
    let stopped = async {
        it.until("it to stop", || !it.room.is_playing()).await;
        asked.elapsed().as_secs_f64()
    };
    let ((), after) = tokio::join!(it.say("Wait, stop. What is two plus two?"), stopped);
    it.check(&format!("talking over it stops it, after {after:.2} s"), it.world.view().phase == Phase::Listening);
    let (_, answer) = it.reply(before).await;
    it.check("it answers the new question", answer.contains("four"));
    it.check(
        "the bot knows how much was heard",
        it.world.last_sent().contains("The user heard your last reply up to: \"Old Marta"),
    );
    it.quiet().await;

    let before = count();
    let thump = |at: usize| it.room.air().hiss() * 0.4 * (-(at as f32) / 900.0).exp();
    it.hear((0..4_000).map(thump).collect()).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    it.check("a thump says nothing", count() == before);

    // From here on they look at Waffle's chat, and the call goes on as before.
    it.world.act(switch("w"));
    it.world.wait("Waffle's chat", |view| view.shown().name == "Waffle").await;

    it.say("How many projects do I have on").await;
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    it.say("this Mac?").await;
    let (said, _) = it.reply(before).await;
    it.check("a pause in the middle of a sentence stays one question", said.contains("projects") && said.contains("mac"));
    it.quiet().await;

    let before = count();
    it.say("Ask me if you should count them.").await;
    it.reply(before).await;
    it.quiet().await;
    it.say("Yes, count my projects now.").await;
    let (_, answer) = it.reply(before + 2).await;
    it.check("repeating its words back is an answer and not an echo", answer.contains("three"));
    it.quiet().await;

    let before = count();
    it.say("What's the capital of France?").await;
    it.until("thinking", || it.world.view().phase == Phase::Thinking).await;
    it.say("And of Spain too?").await;
    let (said, _) = it.reply(before).await;
    it.check("adding something while it thinks counts", said.contains("france") && said.contains("spain"));
    it.quiet().await;

    it.check("opening another chat leaves the call with the bot they talk to", name(&it.world.view()) == "T3Bot");
    it.world.act(Act::HangUp);
    it.until("the microphone to close", || it.room.air().listener.is_none()).await;
    it.world.wait("the end of the call", |view| view.phase == Phase::Ready && !view.is_hands_free).await;
    assert_eq!(*it.failed.lock().unwrap(), Vec::<String>::new());
}
