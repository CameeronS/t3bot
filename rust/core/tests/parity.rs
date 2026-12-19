//! Holds the Rust code to what the Swift code answers. `rust/parity/record.sh` makes the recording.
//! `T3BOT_GOLDEN` points at another one, such as a much longer one for a deep check.

use std::{collections::HashMap, sync::LazyLock};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use t3bot_core::{
    brain, client,
    deletion::{Answer, Deletion},
    manners,
    orders::{self, Order, ThreadRef},
    overview, roster, shelf, sign_in, speech_text, voices, watcher,
};

static GOLDEN: LazyLock<Value> = LazyLock::new(|| {
    let file = std::env::var("T3BOT_GOLDEN").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../parity/golden.json").into());
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
});
const NOW: Timestamp = Timestamp::constant(1_797_500_000, 0);

/// Runs every case, and shows the first few that differ and how many there are.
fn hold(name: &str, check: impl Fn(&Value) -> Vec<(&'static str, Value, Value)>) {
    let cases = GOLDEN[name].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut wrong = 0;
    for case in cases {
        for (what, ours, swift) in check(case) {
            if ours == swift {
                continue;
            }
            wrong += 1;
            if wrong <= 5 {
                eprintln!("{name}, {what}\n  case:  {case}\n  Swift: {swift}\n  Rust:  {ours}\n");
            }
        }
    }
    assert_eq!(wrong, 0, "{wrong} answers differ over {} {name} cases", cases.len());
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn list<T: DeserializeOwned>(value: &Value) -> Vec<T> {
    Vec::deserialize(value).unwrap()
}

fn place(thread: &ThreadRef) -> Value {
    json!({"id": thread.id, "environment": thread.environment})
}

fn reply(reply: orders::Reply) -> Value {
    let orders: Vec<Value> = reply
        .orders
        .iter()
        .map(|order| match order {
            Order::Tell(thread, words) => json!({"tell": place(thread), "message": words}),
            Order::Send { to, message } => json!({"send": to, "message": message}),
            Order::Watch(thread) => json!({"watch": place(thread)}),
            Order::Back => json!({"back": true}),
            Order::Name(name) => json!({"name": name}),
            Order::Icon(place) => json!({"icon": place}),
            Order::Voice(name) => json!({"voice": name}),
            Order::Speed(speed) => json!({"speed": speed}),
            Order::Create { name, job } => json!({"create": name, "job": job}),
            Order::Switch(name) => json!({"switch": name}),
            Order::Job(job) => json!({"job": job}),
            Order::Delete(name) => json!({"delete": name}),
            Order::Read(name) => json!({"read": name}),
        })
        .collect();
    json!({"speech": reply.speech, "orders": orders, "passingOn": reply.is_passing_on})
}

#[test]
fn speech_text() {
    hold("clean", |case| vec![("clean", speech_text::clean(text(&case["in"])).into(), case["out"].clone())]);
    hold("spoken", |case| vec![("spoken", speech_text::spoken(text(&case["in"])).into(), case["out"].clone())]);
}

#[test]
fn replies_as_they_grow() {
    hold("growing", |case| {
        let (whole, mut feed) = (text(&case["in"]), speech_text::SentenceFeed::default());
        let mut all: Vec<_> = case["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| {
                let so_far = &whole[..step["upTo"].as_u64().unwrap() as usize];
                ("a step", json!(feed.feed(&orders::read(so_far, false).speech, false)), step["out"].clone())
            })
            .collect();
        all.push(("the end", json!(feed.feed(&orders::read(whole, true).speech, true)), case["last"].clone()));
        all
    });
}

#[test]
fn orders_in_replies() {
    hold("orders", |case| {
        vec![
            ("so far", reply(orders::read(text(&case["in"]), false)), case["partial"].clone()),
            ("complete", reply(orders::read(text(&case["in"]), true)), case["final"].clone()),
        ]
    });
}

#[test]
fn replies_from_the_bot_itself() {
    hold("forBot", |case| {
        let reply = text(&case["in"]);
        let orders = orders::read(reply, true).orders;
        let outcome = brain::Outcome {
            display: vec![],
            text: reply.into(),
            ending: brain::Ending::Finished,
            orders,
            run: None,
            began: NOW,
        };
        vec![("for bot", outcome.is_for_bot().into(), case["out"].clone())]
    });
}

#[test]
fn deleting_bots() {
    let check = |case: &Value| {
        let bots = list::<String>(&case["names"]).iter().map(|name| roster::Profile::new(name, "Zoey")).collect();
        let deletion = Deletion { speaker: "first".into(), bots };
        let answer = match deletion.answer(text(&case["in"])) {
            Answer::Yes => "yes",
            Answer::Unclear => "unclear",
            Answer::Other => "other",
        };
        vec![
            ("question", json!(deletion.question()), case["question"].clone()),
            ("answer", answer.into(), case["answer"].clone()),
        ]
    };
    hold("deletion", check);
    hold("refusal", check);
}

#[test]
fn manners_on_a_call() {
    hold("manners", |case| {
        let heard = text(&case["in"]);
        vec![
            ("unfinished", manners::sounds_unfinished(heard).into(), case["unfinished"].clone()),
            ("cutting in", manners::is_cutting_in(heard).into(), case["cuttingIn"].clone()),
            ("echo", manners::is_echo(heard, text(&case["spoken"])).into(), case["echo"].clone()),
        ]
    });
}

#[test]
fn instructions() {
    hold("instructions", |case| {
        vec![
            // The rules about seeing into other bots are this app's own, so Swift's are the rest.
            (
                "instructions",
                brain::instructions(text(&case["job"])).replacen(&brain::oversight(), "", 1).into(),
                case["out"].clone(),
            ),
            ("lesson", brain::lesson(text(&case["job"])).into(), lesson_now(&case["lesson"])),
        ]
    });
}

/// Swift's lesson, from before the instructions grew the rules only this app has.
fn lesson_now(swift: &Value) -> Value {
    let (version, job) = text(swift).split_once(' ').unwrap();
    assert_eq!(version, "12");
    format!("{} {job}", brain::INSTRUCTIONS_VERSION).into()
}

#[test]
fn voices_by_name() {
    hold("voices", |case| vec![("voice", json!(voices::named(text(&case["in"]))), case["out"].clone())]);
}

#[test]
fn conversation() {
    hold("lines", |case| {
        let lines = brain::lines(&list::<client::Message>(&case["messages"]), |_| vec![]);
        // Swift still reads adjacent replies and sent cards as one utterance.
        let mut ours: Vec<Value> = vec![];
        for line in lines {
            let user = line.kind == brain::Kind::User;
            let note = line.kind == brain::Kind::Note;
            let text = match line.kind {
                brain::Kind::SentThread(_) => format!("Sent: “{}”", line.text),
                brain::Kind::Sent(to) => format!("Sent to {to}: “{}”", line.text),
                brain::Kind::Reply | brain::Kind::News(_) => speech_text::spoken(&line.text),
                _ => line.text,
            };
            if !user
                && !note
                && let Some(last) = ours.last_mut()
                && last["isUser"] == false
                && last["isNote"] == false
            {
                last["text"] = format!("{} {text}", last["text"].as_str().unwrap()).into();
            } else {
                ours.push(json!({
                    "isUser": user, "isNote": note, "text": text, "imageCount": line.image_count,
                    "isTyped": line.input != brain::Input::Spoken,
                }));
            }
        }
        vec![("lines", ours.into(), case["out"].clone())]
    });
}

#[test]
fn overview_in_words() {
    let machines = [(None, "This Mac"), (Some("e1"), "PC"), (Some("e2"), "VM")]
        .map(|(id, name)| overview::Machine { id: id.map(String::from), name: name.into() });
    hold("overview", |case| {
        let states: HashMap<_, _> = case["states"]
            .as_array()
            .unwrap()
            .iter()
            .map(|state| {
                let checked = NOW - SignedDuration::from_secs(state["age"].as_i64().unwrap());
                (
                    text(&state["machine"]).to_string(),
                    overview::State { threads: list(&state["threads"]), projects: list(&state["projects"]), checked },
                )
            })
            .collect();
        let report = overview::write(&machines, &states, NOW);
        vec![("text", report.text.into(), case["text"].clone()), ("key", report.key.into(), case["key"].clone())]
    });
}

#[test]
fn watching_threads() {
    hold("watcher", |case| {
        let mut watch =
            watcher::Watch { thread: ThreadRef { id: "t1".into(), environment: None }, since: NOW, told: None, has_asked: false };
        let mut all = vec![];
        for step in case["steps"].as_array().unwrap() {
            let look: Option<client::Snapshot> = Deserialize::deserialize(&step["look"]).unwrap();
            let now = NOW + SignedDuration::from_secs(step["after"].as_i64().unwrap());
            let (next, news) = watcher::step(&watch, look.as_ref(), now);
            let news = news.map(|news| {
                json!({
                    "name": news.name, "needsAnswer": news.needs_answer, "status": news.status, "text": news.text,
                })
            });
            all.push(("news", json!(news), step["news"].clone()));
            all.push((
                "next",
                json!(next.as_ref().map(|next| json!({"told": next.told, "hasAsked": next.has_asked}))),
                step["next"].clone(),
            ));
            let Some(next) = next else { break };
            watch = next;
        }
        all
    });
}

#[test]
fn threads_in_groups() {
    hold("shelf", |case| {
        let threads: Vec<shelf::StartedThread> = list(&case["threads"]);
        let strays: Vec<_> =
            shelf::strays(&threads, "b", &["Potato"], NOW).iter().map(|thread| thread.thread_id.clone()).collect();
        let home = shelf::home(&threads, "b", &["Potato"]).map(|group| group.id.clone());
        vec![("strays", json!(strays), case["strays"].clone()), ("home", json!(home), case["home"].clone())]
    });
}

#[test]
fn sign_in_form() {
    hold("form", |case| vec![("form", sign_in::form(&[("a", text(&case["in"]))]).into(), case["out"].clone())]);
}

/// What the Swift app has saved opens here, and what is saved here opens there.
#[test]
fn saved_files() {
    // 1 and 1.0 are the same number in JSON, but not to serde.
    fn plain(value: Value) -> Value {
        match value {
            Value::Number(number) => number.as_f64().into(),
            Value::Array(all) => all.into_iter().map(plain).collect(),
            Value::Object(all) => all.into_iter().map(|(name, value)| (name, plain(value))).collect(),
            other => other,
        }
    }
    fn back_and_forth<T: DeserializeOwned + serde::Serialize>(saved: &Value) -> T {
        let value: T = serde_json::from_str(text(saved)).unwrap();
        assert_eq!(plain(serde_json::to_value(&value).unwrap()), plain(serde_json::from_str(text(saved)).unwrap()));
        value
    }
    let saved = &GOLDEN["saved"];
    let roster: roster::Roster = back_and_forth(&saved["roster"]);
    assert_eq!(roster.current().thread.as_deref(), Some("t1"));
    assert_eq!(roster.named("max").map(|max| max.job.as_str()), Some("Cook"));
    let watches: Vec<watcher::Watch> = back_and_forth(&saved["watches"]);
    assert_eq!((watches[0].since, watches[0].told.as_deref()), (NOW, Some("r1")));
}
