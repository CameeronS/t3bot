//! The rules the user sets for one bot. They aren't part of its job or its conversation: the app keeps them with the
//! bot and sends the ones that are on along with every message to it, so a change counts from the next message on.
//!
//! The user changes them in the bot's window, or asks the bot to. A bot only ever proposes a change, and the app
//! asks the user itself. Only their own yes, or a click in the window, carries it out, so no bot can add a rule.

use serde::{Deserialize, Serialize};

use crate::deletion::Answer;

/// One rule, as the user sees it in the bot's window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub text: String,
    /// A rule that's off stays in the list but isn't followed.
    pub is_on: bool,
    pub added_by: Author,
    /// Milliseconds since 1970.
    pub added_at: i64,
}

/// Who wrote a rule down. The user approved every rule either way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "name", rename_all = "camelCase")]
pub enum Author {
    /// Typed in the bot's window.
    User,
    /// Proposed by the bot with this name, usually because the user asked it to, and approved by the user.
    Bot(String),
}

/// A change to a bot's rules. `R` says which rule: its number in the bot's block (from 1) when a bot wrote it,
/// and its id once the app found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Change<R> {
    Add { text: String },
    Edit { rule: R, text: String },
    Remove { rule: R },
    Switch { rule: R, is_on: bool },
}

impl Change<usize> {
    /// The same change with the rule's id, or none when there's no rule with that number.
    pub fn find(self, _rules: &[Rule]) -> Option<Change<String>> {
        todo!("rules: number to id")
    }
}

/// Makes the change, and returns whether anything changed. `by` and `now` only matter for a new rule.
pub fn apply(_rules: &mut Vec<Rule>, _change: &Change<String>, _by: Author, _now: i64) -> bool {
    todo!("rules: apply")
}

/// What goes along with every message to the bot: each rule with its number, the ones that are off apart. None when
/// there are no rules at all.
pub fn block(_rules: &[Rule]) -> Option<String> {
    todo!("rules: block")
}

/// A change a bot proposed, which the app asks the user about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// The id of the bot that proposed it. Its rules are the ones that change.
    pub speaker: String,
    /// Its name now, for `Author::Bot`.
    pub speaker_name: String,
    pub change: Change<String>,
}

impl Proposal {
    /// What the app says, with the question last so a quick yes doesn't come while the bot is still talking.
    pub fn question(&self, _rules: &[Rule]) -> Vec<String> {
        todo!("rules: question")
    }

    /// What the user's next words mean. As with `Deletion::answer`, only words known to agree make a yes.
    pub fn answer(&self, _text: &str) -> Answer {
        todo!("rules: answer")
    }
}
