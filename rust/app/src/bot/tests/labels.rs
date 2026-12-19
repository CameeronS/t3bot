//! The name of the bot that started a thread, in its title in T3 Code.

use super::*;

/// Every bot starts the thread it's asked to, by only keeping an eye on it.
fn obedient(_: &str, message: &str) -> Reply {
    let first = message.lines().next().unwrap_or_default();
    done(&match first.strip_prefix("Start ") {
        Some(threads) => threads.split(", ").map(|thread| format!("(watch {thread})\n")).collect::<String>() + "On it.",
        None => "Okay.".into(),
    })
}

/// The titles threads were given, and on which machine.
fn renames(world: &World) -> Vec<(String, String, Option<String>)> {
    let text = |value: &Value| value.as_str().map(String::from);
    let calls = world.server.calls("t3_thread_update").into_iter().map(|call| call.args());
    let work = calls.filter(|it| world.threads.work(it).is_some());
    work.map(|it| (text(&it["threadId"]).unwrap(), text(&it["title"]).unwrap(), text(&it["environmentId"]))).collect()
}

fn contacts(view: &View) -> Vec<&str> {
    view.contacts.iter().map(|contact| contact.name.as_str()).collect()
}

/// Looks at the threads again, as it does when the user starts to type.
fn look_again(world: &World) {
    let bot = world.view().roster.current().id.clone();
    for text in ["", "H"] {
        world.act(Act::Type { bot: bot.clone(), text: text.into() });
    }
}

#[tokio::test]
async fn a_thread_a_bot_starts_gets_its_name_in_t3_code_but_not_here() {
    let world = World::start(obedient).await;
    world.threads.start("login", "Fix the login page", None);
    assert_eq!(last(&world.say("Start login").await), "On it.");
    world.until("the label", || world.threads.title("login") == "[T3Bot] Fix the login page").await;
    look_again(&world);
    let view = world.wait("the thread", |view| view.contacts.len() == 2).await;
    assert_eq!(contacts(&view), ["Dashboard", "Fix the login page"]);

    world.answer(|_, message| done(if message.starts_with("Tell") { "(tell login)\nUse passkeys." } else { "Okay." }));
    let view = world.say("Tell it to use passkeys").await;
    assert_eq!(last(&view), "Use passkeys.");
    assert_eq!(view.lines.last().unwrap().kind, t3bot_core::brain::Kind::SentThread("Fix the login page".into()));
    assert_eq!(view.contact.as_ref().map(|contact| contact.name.as_str()), Some("Fix the login page"));
    let told = world.sent_to("main").concat();
    assert!(told.contains("\"[T3Bot] Fix the login page\""), "the bots see the whole title: {told}");
}

#[tokio::test]
async fn only_a_new_thread_of_a_bot_gets_a_label() {
    let world = World::start(obedient).await;
    for thread in ["labelled", "old", "users", "undated", "new"] {
        world.threads.start(thread, "Fix it", None);
    }
    world.threads.rename("labelled", "[T3Bot] Fix it");
    for (thread, key, value) in [
        ("old", "createdAt", json!("2026-12-18T00:00:00.000Z")),
        ("users", "createdBy", json!("user")),
        ("undated", "createdAt", Value::Null),
    ] {
        world.threads.started.lock().unwrap().iter_mut().find(|it| it["threadId"] == thread).unwrap()[key] = value;
    }
    world.say("Start labelled, old, users, undated, new").await;
    world.until("the label", || world.threads.title("new") == "[T3Bot] Fix it").await;
    // Another bot asked to watch one too didn't start it.
    world.threads.start("next", "Fix it", None);
    world.act(switch("w"));
    world.wait("Waffle", |view| name(view) == "Waffle" && view.can_submit()).await;
    world.say("Start new, next").await;
    world.until("the other label", || world.threads.title("next") == "[Waffle] Fix it").await;
    look_again(&world);
    world.wait("the threads", |view| view.contacts.len() == 7).await;
    let here = |thread: &str, title: &str| (thread.to_string(), title.to_string(), None);
    assert_eq!(renames(&world), [here("new", "[T3Bot] Fix it"), here("next", "[Waffle] Fix it")]);
}

#[tokio::test]
async fn a_bot_another_one_asked_signs_its_own_threads() {
    let world = World::start(|thread, message| match message {
        _ if message.starts_with("Ask Zebra") => done("(send Zebra)\nStart login"),
        _ if thread != "main" && message.contains("Start login") => done("(watch login)\nOn it."),
        _ => done("Okay."),
    })
    .await;
    world.threads.start("login", "Fix the login page", None);
    world.say("Ask Zebra to fix it").await;
    world.until("the label", || world.threads.title("login") == "[Zebra] Fix the login page").await;
}

#[tokio::test]
async fn a_renamed_thread_gets_its_label_back_even_after_a_restart() {
    let mut world = World::start(obedient).await;
    world.threads.start("login", "Fix the login page", None);
    world.threads.start("users", "[Waffle] Mine", None);
    world.say("Start login").await;
    world.until("the label", || world.threads.title("login") == "[T3Bot] Fix the login page").await;
    for title in ["Log in with a passkey", "[Waffle] [T3Bot] Log in with a passkey"] {
        world.threads.rename("login", title);
        look_again(&world);
        world.until(title, || world.threads.title("login") == "[T3Bot] Log in with a passkey").await;
    }
    // It keeps the name the bot had when it started the thread.
    world.act(Act::Rename { id: "first".into(), name: "Max".into() });
    world.wait("the name", |view| name(view) == "Max").await;
    world.until("the save", || world.read("support/settings.json").contains("Max")).await;
    world.bot = None;
    world.threads.rename("login", "Passkeys");
    world.open();
    world.until("the label after a restart", || world.threads.title("login") == "[T3Bot] Passkeys").await;
    let view = world.wait("the threads", |view| view.contacts.len() == 3).await;
    assert_eq!(contacts(&view), ["Dashboard", "Passkeys", "Mine"]);
    assert_eq!(world.threads.title("users"), "[Waffle] Mine", "nobody remembers that one");
}

#[tokio::test]
async fn one_look_is_enough_for_a_thread_renamed_right_after_the_last() {
    let world = World::start(obedient).await;
    world.threads.start("login", "Fix the login page", None);
    world.say("Start login").await;
    world.until("the label", || world.threads.title("login") == "[T3Bot] Fix the login page").await;
    look_again(&world);
    world.wait("the thread", |view| view.contacts.len() == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    world.threads.rename("login", "Passkeys");
    look_again(&world);
    world.until("the label", || world.threads.title("login") == "[T3Bot] Passkeys").await;
}

#[tokio::test]
async fn a_thread_on_another_machine_is_labelled_there() {
    let world = World::start(obedient).await;
    *world.threads.mac.lock().unwrap() = Some(json!({"projects": []}));
    world.threads.start("gone-to-mac", "Fix the login page", Some("mac"));
    world.say("Start gone-to-mac on mac").await;
    world.until("the label", || !renames(&world).is_empty()).await;
    assert_eq!(renames(&world), [("gone-to-mac".into(), "[T3Bot] Fix the login page".into(), Some("mac".into()))]);
}

#[tokio::test]
async fn only_the_last_two_hundred_threads_are_remembered() {
    let mut world = World::new(obedient).await;
    let mut settings: Value = serde_json::from_str(&world.read("support/settings.json")).unwrap();
    let labels: Vec<_> = (0..200).map(|id| json!({"thread": {"id": id.to_string()}, "bot": "T3Bot"})).collect();
    settings["labels"] = labels.into();
    write(world.folder.path().join("support/settings.json"), settings.to_string());
    world.open();
    world.threads.start("login", "Fix the login page", None);
    world.say("Start login").await;
    world.until("the label", || world.threads.title("login") == "[T3Bot] Fix the login page").await;
    let saved = || serde_json::from_str::<Value>(&world.read("support/settings.json")).ok()?["labels"].as_array().cloned();
    let saved = world.wait_for("the save", || saved().filter(|it| it.last().unwrap()["thread"]["id"] == "login")).await;
    assert_eq!((saved.len(), &saved[0]["thread"]["id"]), (200, &json!("1")));
}
