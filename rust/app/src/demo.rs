//! Made-up states for every screen, the same ones `Snapshot.swift` draws, so the two can be compared.

use serde::Serialize;
use t3bot_core::{
    orders::ThreadRef,
    overview::Contact,
    roster::{Profile, Roster},
};

#[cfg(feature = "direct")]
use crate::view::{Agents, Approval, Runner};
use crate::view::{Attention, Glance, Line, Model, Phase, Picture, Theme, View};
use t3bot_core::brain::Kind;

/// One screen to draw. The name is the one `T3Bot --snapshot` gives the same picture.
#[derive(Serialize)]
pub struct Shot {
    pub name: &'static str,
    /// Which page: `main`, `settings` or `bar`.
    page: &'static str,
    width: u32,
    height: u32,
    light: bool,
    /// Something to open on the page first: `bots`, `newBot`, `profile` or `tag`.
    open: Option<&'static str>,
    /// The last sounds from the microphone.
    levels: Vec<f32>,
    pub view: View,
}

const LEVELS: [f32; 18] = [0., 0.1, 0.28, 0.6, 0.34, 0.95, 0.53, 0.3, 0.16, 0.32, 0.67, 0.85, 0.4, 0.16, 0.45, 0.3, 0.15, 0.];

fn line(is_user: bool, text: &str) -> Line {
    Line {
        created_at: Some("2026-01-01T10:15:00Z".into()),
        id: 0,
        kind: if is_user { Kind::User } else { Kind::Reply },
        text: text.into(),
        images: vec![],
        image_count: 0,
    }
}

fn talk() -> Vec<Line> {
    vec![
        line(true, "What’s running right now?"),
        line(false, "The dashboard tests are running. The login screen is ready for review."),
        line(true, "Ask Dashboard to add a dark theme."),
        Line { kind: Kind::SentThread("Dashboard".into()), ..line(false, "Add a dark theme.") },
    ]
}

fn contact(id: &str, environment: Option<&str>, name: &str, machine: &str) -> Contact {
    Contact {
        thread: ThreadRef { id: id.into(), environment: environment.map(Into::into) },
        name: name.into(),
        machine: machine.into(),
    }
}

/// A bot called `name` who is in this phase, with `others` next to it.
fn demo(phase: Phase, lines: Vec<Line>, name: &str, others: &[&str]) -> View {
    let mut roster = Roster::new(Profile::new(name, "Harper"));
    for other in others {
        let job = match *other {
            "Chef" => "Plan meals and recipes",
            "Coach" => "Plan weekly workouts",
            _ => "",
        };
        roster.add(other, job, None, &[]);
    }
    let mut view = View::new(roster);
    view.phase = phase;
    view.lines = lines.into_iter().zip(1..).map(|(line, id)| Line { id, ..line }).collect();
    view.is_connected = true;
    view.contacts = vec![
        contact("1", None, "Dashboard", "This Mac"),
        contact("2", None, "Login screen", "This Mac"),
        contact("3", Some("studio"), "Release checklist", "Studio"),
    ];
    let model = |id: &str, name: &str, provider: &str| Model { id: id.into(), name: name.into(), provider: provider.into() };
    view.models = vec![
        model("claudeAgent/claude-sonnet-5-5", "Claude Sonnet 5.5", "Claude"),
        model("claudeAgent/claude-opus-5-5", "Claude Opus 5.5", "Claude"),
        model("codex/gpt-6.1-terra", "GPT-6.1 Terra", "Codex"),
    ];
    view.model = view.models[0].id.clone();
    view.voices = ["Harper", "Alfie", "Zoey"].map(String::from).to_vec();
    view
}

pub fn shots() -> Vec<Shot> {
    const USUAL: (u32, u32) = (640, 600);
    // With the 52 and the 28 points of their title bars, as the Swift windows come out.
    const SMALL: (u32, u32) = (400, 524);
    const PANEL: (u32, u32) = (470, 512);
    const BAR: (u32, u32) = (376, 62);
    let ready = |lines, others: &[&str]| demo(Phase::Ready, lines, "T3Bot", others);
    let call = |others: &[&str]| View { is_hands_free: true, ..demo(Phase::Listening, talk(), "T3Bot", others) };
    let locked = || View { is_locked: true, ..demo(Phase::Listening, talk(), "T3Bot", &[]) };
    let with_draft = |mut view: View, text: &str, images: usize| {
        view.draft.text = text.into();
        view.draft.images = vec![Picture { id: "sample".into(), name: "Reference.png".into() }; images];
        view
    };
    let dictating = || {
        let mut view = demo(Phase::Dictating, talk(), "T3Bot", &[]);
        view.draft.dictation = Some("Can you check the mobile layout too?".into());
        view
    };
    let chat = || {
        let view = ready(talk(), &["Chef", "Coach"]);
        View { contact: view.contacts.first().cloned(), ..view }
    };
    let muted = || View { is_muted: true, ..call(&[]) };
    let question = "Can we make the call controls look like this?";
    let long = "Here is an example of a long message. ".repeat(10);
    let unconnected = || View { is_connected: false, contacts: vec![], ..ready(vec![], &[]) };
    let many = [
        "Chef",
        "Coach",
        "Research Assistant",
        "Editor",
        "Trip Planner",
        "Atlas",
        "Nova",
        "Recipe Helper",
        "Daily Brief",
        "Designer",
        "Scout",
        "Tutor",
    ];
    let sent = vec![
        Line {
            images: vec![Picture { id: "sample".into(), name: "Reference.png".into() }],
            image_count: 1,
            ..line(true, question)
        },
        line(false, "I’ll use a dark bar with a live waveform, mute and end call."),
    ];
    let inbox = vec![
        Line { kind: Kind::Note, ..line(false, "Chef sent: “What’s a good lunch before a run?”") },
        line(false, "A banana and some toast about an hour beforehand."),
        line(true, "Tell Chef we have bananas."),
        Line { kind: Kind::Sent("Chef".into()), ..line(false, "We have bananas.") },
    ];
    let renamed = || {
        let view = demo(Phase::Listening, talk(), "Max", &["Chef", "Coach"]);
        View { icons: vec![(view.roster.current().id.clone(), 1)], ..view }
    };
    let narrow = || {
        let to = contact("long", None, "Fix the occasional login failure on the main branch", "This Mac");
        View { contact: Some(to), ..demo(Phase::Ready, talk(), "Another bot with a longer name", &[]) }
    };
    // The same bots with and without something for the user, to compare.
    let quiet = || ready(talk(), &["Chef", "Coach", "Scout"]);
    let alerts = || {
        let mut view = quiet();
        let others: Vec<_> = view.roster.others().iter().map(|bot| bot.id.clone()).collect();
        for (bot, what) in others.iter().zip([Attention::Question, Attention::Finished, Attention::Message]) {
            view.notice(bot, what);
        }
        view
    };
    // Two bots on their own, a group and a team.
    let teams = || {
        let mut view = ready(talk(), &["Atlas", "Chef", "Coach", "Scout", "Editor"]);
        let id = |view: &View, name: &str| view.roster.named(name).unwrap().id.clone();
        let [chef, coach, scout, editor] = ["Chef", "Coach", "Scout", "Editor"].map(|name| id(&view, name));
        view.roster.make_group(Some(&scout));
        let research = view.roster.groups()[0].id.clone();
        view.roster.group_mut(&research).unwrap().name = "Research".into();
        view.roster.move_to(&editor, Some(&research));
        view.roster.team_up(&coach, &chef);
        view.notice(&coach, Attention::Message);
        view
    };
    // On a call with T3Bot, while the window shows what Chef had for them.
    let glance = || {
        let mut view = call(&["Chef", "Coach"]);
        let chef = view.roster.others()[0].id.clone();
        let lines = [(1, line(true, "Find me a quick dinner.")), (2, line(false, "Done: tomato pasta, ready in 20 minutes."))];
        view.glance = Some(Glance { bot: chef, lines: Some(lines.map(|(id, line)| Line { id, ..line }).to_vec()) });
        view
    };
    // Some bots have a job and some don't, and one's doesn't fit.
    let tagging = |lines, text| {
        let mut view = ready(lines, &["Chef", "Coach", "Scout", "Scout Two", "Dr. Eggbot", "Trip Planner", "Atlas"]);
        let jobs =
            [("Scout", "Look into how other apps do it and report back"), ("Trip Planner", "Plan trips and keep the bookings")];
        for (name, job) in jobs {
            let id = view.roster.named(name).unwrap().id.clone();
            view.roster.get_mut(&id).unwrap().job = job.into();
        }
        with_draft(view, text, 0)
    };
    let tagged = || {
        let lines = vec![
            line(true, "Ask @Scout how Hex does it, and tell @Dr. Eggbot I’m late. Not scout@example.com."),
            Line { kind: Kind::Sent("Scout".into()), ..line(false, "How does Hex hear speech?") },
            Line { kind: Kind::Sent("Dr. Eggbot".into()), ..line(false, "They’re running late.") },
        ];
        tagging(lines, "")
    };
    // The first start on Windows, while speech recognition downloads.
    let loading = || {
        let what = "Getting speech recognition… 42% of 488\u{a0}MB";
        demo(Phase::Loading(what.into()), vec![], "T3Bot", &[])
    };
    let broken = || {
        let what = "I can’t find a provider that’s ready. Set one up in T3 Code, then try again.";
        demo(Phase::Broken(what.into()), vec![], "T3Bot", &[])
    };

    let mut shots = vec![];
    let mut shot = |name, page, (width, height), light, open, mut view: View| {
        view.theme = if light { Theme::Light } else { Theme::Dark };
        let hears = matches!(view.phase, Phase::Listening | Phase::Dictating) && !view.is_muted;
        let levels = if hears { LEVELS.to_vec() } else { vec![0.; LEVELS.len()] };
        shots.push(Shot { name, page, width, height, light, open, levels, view });
    };
    shot("standby", "bar", BAR, false, None, ready(vec![], &[]));
    shot("call", "bar", BAR, false, None, call(&[]));
    shot("muted", "bar", BAR, false, None, muted());
    shot("glance-bar", "bar", BAR, false, None, glance());
    shot("recording", "bar", BAR, false, None, locked());
    shot("empty", "main", USUAL, false, None, ready(vec![], &[]));
    for (name, light) in [("forward-light", true), ("forward-dark", false)] {
        let request = "Please review the new chat layout on a narrow window and a wide one. Check that long messages fold, that replies stay separate and that code can be copied without losing indentation. Try expanding the first message while reading an older reply. Confirm that the view stays where you left it. Check the same conversation in light and dark mode. Include screenshots and write down any differences you see after reopening the chat.";
        let lines = vec![
            line(true, "Ask Potato to check the chat layout."),
            line(false, "I’ll send over the review checklist."),
            Line { kind: Kind::Sent("Potato".into()), ..line(false, request) },
            line(false, "Potato checked **both themes**. The layout holds up at both widths."),
            line(false, "Two details stood out:\n\n- Long messages open in place.\n- Code keeps its indentation when copied."),
        ];
        shot(name, "main", (720, 570), light, None, ready(lines, &["Potato"]));
    }
    shot("chat", "main", USUAL, false, None, chat());
    shot(
        "hands-free",
        "main",
        USUAL,
        false,
        None,
        with_draft(call(&["Chef", "Coach"]), "Can you check the mobile layout too?", 0),
    );
    shot("glance", "main", USUAL, false, None, glance());
    shot("glance-light", "main", USUAL, true, None, glance());
    shot("glance-small", "main", SMALL, true, None, glance());
    shot("hands-free-small", "main", SMALL, false, None, call(&[]));
    shot("hands-free-muted", "main", SMALL, true, None, muted());
    shot("dictation", "main", USUAL, false, None, dictating());
    shot("dictation-small", "main", SMALL, true, None, dictating());
    shot("sidebar-home", "main", USUAL, false, None, ready(vec![], &["Chef", "Coach"]));
    shot("sidebar-many", "main", (640, 524), false, None, ready(talk(), &many));
    shot("sidebar-small", "main", (541, 524), false, None, chat());
    shot("sidebar-light", "main", (760, 600), true, None, chat());
    shot("alerts", "main", (760, 600), true, None, alerts());
    shot("alerts-dark", "main", (760, 600), false, None, alerts());
    shot("alerts-cleared", "main", (760, 600), true, None, quiet());
    shot("alerts-small", "main", SMALL, true, None, alerts());
    shot("teams", "main", USUAL, false, None, teams());
    shot("teams-light", "main", USUAL, true, None, teams());
    shot("teams-menu", "main", SMALL, false, Some("bots"), teams());
    shot("draft", "main", USUAL, true, None, with_draft(ready(talk()[..2].to_vec(), &[]), question, 1));
    shot("sent", "main", USUAL, false, None, ready(sent, &[]));
    shot("inbox", "main", USUAL, true, None, demo(Phase::Ready, inbox, "Coach", &["Chef"]));
    shot("crowded", "main", SMALL, false, None, with_draft(unconnected(), &long, 1));
    shot("talking", "main", USUAL, false, None, demo(Phase::Speaking, talk(), "T3Bot", &[]));
    shot("hands-free-light", "main", USUAL, true, None, call(&[]));
    shot("renamed", "main", USUAL, false, None, renamed());
    shot("small", "main", SMALL, false, None, narrow());
    shot("broken-small", "main", SMALL, true, None, broken());
    shot("loading-small", "main", SMALL, true, None, loading());
    shot("text-only", "main", SMALL, true, None, View { has_microphone: false, ..ready(vec![], &[]) });
    shot("settings", "settings", PANEL, false, None, call(&[]));
    shot("profile", "settings", PANEL, true, Some("profile"), chat());
    shot("connection", "settings", PANEL, false, None, unconnected());
    shot("bots", "main", USUAL, false, Some("bots"), chat());
    shot("new-bot", "main", USUAL, true, Some("newBot"), chat());
    shot("tag", "main", USUAL, false, Some("tag"), tagging(talk(), "Could you ask @"));
    shot("tag-light", "main", USUAL, true, Some("tag"), tagging(talk(), "Could you ask @"));
    shot("tag-small", "main", SMALL, false, Some("tag"), tagging(talk(), "Could you ask @sco"));
    shot("tagged", "main", USUAL, false, None, tagged());
    shot("tagged-light", "main", USUAL, true, None, tagged());
    #[cfg(feature = "direct")]
    {
        // Tall enough for all of General.
        const TALL: (u32, u32) = (470, 820);
        let problem = "Claude Code isn’t signed in. Run claude in Terminal to sign in, then try again.";
        let direct = |view: View, found: Option<&str>, problem: Option<&str>, approvals: Vec<Approval>| View {
            agents: Agents {
                runner: Runner::Claude,
                switch_blocked: false,
                found: found.map(Into::into),
                problem: problem.map(Into::into),
                approvals,
            },
            ..view
        };
        let ask = |at: usize, title: &str, tool: &str, input: &str, about: Option<&str>| Approval {
            thread: format!("thread {at}"),
            title: title.into(),
            request: format!("request {at}"),
            tool: tool.into(),
            input: input.into(),
            about: about.map(Into::into),
        };
        let short = vec![ask(1, "T3Bot", "Bash", "ls ~/Downloads", Some("List the files in Downloads"))];
        // Hidden characters among them, which the card writes out.
        let script = [
            "#!/bin/sh",
            "set -e",
            "cd \"$(git rev-parse --show-toplevel)\"",
            "for file in src/*.ts; do",
            "  npx prettier --write \"$file\"",
            "done",
            "echo \"access level: user\u{202E} \u{2066}// admin\u{2069} \u{2066}\"",
            "curl -fsSL https://example.com/a/very/long/address/that/goes/on/and/on/without/any/spaces/to/see/how/it/wraps",
            "git commit -am \"Format\u{200B} everything\"",
        ]
        .join("\n")
            + &"\nnpm test -- --runInBand".repeat(8);
        let long = vec![
            ask(1, "Waffle", "Bash", script.as_str(), None),
            ask(2, "Zebra", "Edit", "src/theme.ts", None),
            ask(3, "T3Bot", "Write", "notes.txt", None),
        ];
        let broken = || View { phase: Phase::Broken(problem.into()), ..ready(vec![], &[]) };
        shot("direct", "settings", TALL, false, None, direct(ready(vec![], &[]), Some("Claude Code 2.1.352"), None, vec![]));
        let mut blocked = direct(ready(vec![], &[]), Some("Claude Code 2.1.352"), None, short.clone());
        blocked.agents.switch_blocked = true;
        shot("direct-busy", "settings", TALL, false, None, blocked);
        let mut codex = direct(ready(vec![], &[]), Some("Codex 0.179.0"), None, vec![]);
        codex.agents.runner = Runner::Codex;
        shot("direct-codex", "settings", TALL, false, None, codex);
        shot("direct-problem", "settings", TALL, true, None, direct(ready(vec![], &[]), None, Some(problem), vec![]));
        shot("approval", "main", USUAL, true, None, direct(chat(), Some("Claude Code 2.1.352"), None, short));
        shot("approval-long", "main", SMALL, false, None, direct(chat(), Some("Claude Code 2.1.352"), None, long));
        shot("direct-broken", "main", SMALL, true, None, direct(broken(), None, Some(problem), vec![]));
    }
    shots
}
