use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::{
    rules::Change,
    speech_text::{is_newline, trim},
};

/// A thread on this computer, or on a linked machine when `environment` is set.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ThreadRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
}

/// Something the brain asks the app to do, written on a line of its own that is never read aloud.
/// The app sends the user's words itself, so they reach a thread as the user's and not an agent's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// `(tell THREAD)` or `(tell THREAD on MACHINE)`. Everything after the line is the message. The brain
    /// sometimes leaves it out, and then the app says it couldn't send it.
    Tell(ThreadRef, String),
    /// `(send NAME)`: pass something on to another of the user's bots. Everything up to the next such
    /// line, or one that deletes, is the message, which may be empty like a tell's.
    Send { to: String, message: String },
    /// `(watch THREAD)`: say so when the thread finishes or needs an answer.
    Watch(ThreadRef),
    /// `(back)`: the user is done talking to a thread.
    Back,
    /// `(name NEW NAME)`: what the bot is called from now on.
    Name(String),
    /// `(icon ADDRESS)`: the web address or file name of a picture to use as the bot's icon.
    Icon(String),
    /// `(voice NAME)`: which of the voices in `voices` the bot speaks with from now on.
    Voice(String),
    /// `(speed N)`: how fast the bot talks from now on, as a `Speed` would read it. The app says when it isn't one.
    Speed(String),
    /// `(new bot NAME: JOB)`: make another bot. The job may be left out.
    Create { name: String, job: String },
    /// `(switch NAME)`: put the user through to another of their bots.
    Switch(String),
    /// `(job JOB)`: what this bot is for from now on.
    Job(String),
    /// `(delete NAME)`: delete another of the user's bots, once they say yes to the app. See `Deletion`.
    Delete(String),
    /// `(read NAME)`: what another of the user's bots has been saying and doing lately. Reading changes nothing there.
    Read(String),
    /// `(rule add TEXT)`, `(rule edit N: TEXT)`, `(rule remove N)`, `(rule on N)` or `(rule off N)`: change this bot's
    /// rules, once the user says yes to the app. See `rules::Proposal`.
    Rule(Change<usize>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub speech: String,
    pub orders: Vec<Order>,
    pub is_passing_on: bool,
}

static ORDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^\((?:back|(?<verb>tell|watch) (?<thread>\S+)(?: on (?<machine>\S+))?|name (?<name>[^()\n]+)",
        r"|icon (?<icon>https:\S+|[^()\n]+)|new bot (?<bot>[^():\n]+)(?::(?<its_job>[^()\n]*))?",
        r"|switch (?<switch>[^()\n]+)|job (?<job>[^()\n]+)|send (?<to>[^()\n]+)|voice (?<voice>[^()\n]+)",
        r"|delete (?<delete>[^()\n]+)|read (?<read>[^()\n]+)|speed (?<speed>[^()\n]+))\)\s*",
    ))
    .unwrap()
});

/// Separates what to say from what to do. Safe to call again as a reply grows: a line that might
/// still become an order is held back until it's complete.
pub fn read(text: &str, is_final: bool) -> Reply {
    let mut reply = Reply::default();
    let mut lines: Vec<&str> = text.split('\n').collect();
    if !is_final && lines.last().is_some_and(|last| has_prefix(trim_spaces(last), "(")) {
        lines.pop();
    }
    let message = |said: &str, rest: &[&str]| trim(&[&[said], rest].concat().join("\n")).to_string();
    let mut next = 0;
    while next < lines.len() {
        let line = lines[next];
        next += 1;
        let mut said = line;
        // The brain sometimes carries on speaking right after an order instead of on a new line.
        if let Some((order, rest)) = order(trim_spaces(line)) {
            said = rest;
            match order {
                Order::Tell(thread, _) => {
                    reply.is_passing_on = true;
                    if is_final {
                        reply.orders.push(Order::Tell(thread, message(said, &lines[next..])));
                    }
                    break;
                }
                Order::Send { to, .. } => {
                    reply.is_passing_on = true;
                    let start = next;
                    let is_next = |line: &&str| ["(send ", "(delete "].iter().any(|order| has_prefix(trim_spaces(line), order));
                    next = lines[start..].iter().position(is_next).map_or(lines.len(), |count| start + count);
                    if is_final {
                        reply.orders.push(Order::Send { to, message: message(said, &lines[start..next]) });
                    }
                    continue;
                }
                order => reply.orders.push(order),
            }
            if said.is_empty() {
                continue;
            }
        }
        if !reply.speech.is_empty() {
            reply.speech.push('\n');
        }
        reply.speech += said;
    }
    reply
}

/// The order a line starts with, its message still empty, and what comes after it on the line.
fn order(line: &str) -> Option<(Order, &str)> {
    if !has_prefix(line, "(") {
        return None;
    }
    // Swift matches whole grapheme clusters, so a letter and its accent count as one. Here one character stands in for each.
    let clusters: Vec<(usize, &str)> = line.grapheme_indices(true).collect();
    let stand_ins: String = clusters
        .iter()
        .map(|(_, cluster)| {
            let mut chars = cluster.chars();
            match (chars.next(), chars.next()) {
                (Some(only), None) => only,
                (Some(first), _) if first.is_whitespace() => '\u{2003}',
                _ => '\u{FFFD}',
            }
        })
        .collect();
    let found = ORDER.captures(&stand_ins)?;
    let place = |at: usize| clusters.get(stand_ins[..at].chars().count()).map_or(line.len(), |(start, _)| *start);
    let part = |name: &str| found.name(name).map(|part| &line[place(part.start())..place(part.end())]);
    let trimmed = |name: &str| part(name).map(|part| trim_spaces(part).to_string());

    let order = if let Some(id) = part("thread") {
        let thread = ThreadRef { id: id.into(), environment: part("machine").map(String::from) };
        if part("verb") == Some("tell") { Order::Tell(thread, String::new()) } else { Order::Watch(thread) }
    } else if let Some(to) = trimmed("to") {
        Order::Send { to, message: String::new() }
    } else if let Some(name) = part("name") {
        Order::Name(name.into())
    } else if let Some(icon) = part("icon") {
        Order::Icon(icon.into())
    } else if let Some(name) = trimmed("bot") {
        Order::Create { name, job: trimmed("its_job").unwrap_or_default() }
    } else if let Some(name) = trimmed("switch") {
        Order::Switch(name)
    } else if let Some(job) = trimmed("job") {
        Order::Job(job)
    } else if let Some(name) = trimmed("voice") {
        Order::Voice(name)
    } else if let Some(speed) = trimmed("speed") {
        Order::Speed(speed)
    } else if let Some(name) = trimmed("delete") {
        Order::Delete(name)
    } else if let Some(name) = trimmed("read") {
        Order::Read(name)
    } else {
        Order::Back
    };
    Some((order, &line[place(found.get_match().end())..]))
}

/// Swift's `.whitespaces`, which has the zero-width space too but no line breaks, not even `\r`.
fn trim_spaces(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() && !is_newline(c) || c == '\u{200B}')
}

/// Swift's `hasPrefix`: the prefix may not end halfway a grapheme cluster.
pub(crate) fn has_prefix(text: &str, prefix: &str) -> bool {
    text.starts_with(prefix) && GraphemeCursor::new(prefix.len(), text.len(), true).is_boundary(text, 0) == Ok(true)
}
