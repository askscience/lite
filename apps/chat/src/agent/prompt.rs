//! The words the model reads: the system prompt (stable, so a provider can
//! cache it), the per-turn `## Context` block, and the notes of the loop
//! (LiteAura's `agent.rs`, `agent_runner.rs`, `chat_summary.rs`).

use serde_json::Value;

/// How the summary of a chat's earlier part opens.
pub const SUMMARY_NOTE: &str = "Notes on the earlier part of this chat (summarized):";

/// The system prompt: who the assistant is, how it works, the app index. It
/// changes only when the apps or the name change (and after a summary).
/// `steady`: the apps' tools run through `call_tool` ([`super::tools::Toolbox::steady`]).
pub fn system(name: &str, index: &str, pictures: &str, summary: &str, steady: bool) -> String {
    let how = if steady {
        "that returns the app's rules and its tools with their arguments. Then run them with call_tool: the tool's name and its arguments."
    } else {
        "that returns the app's rules and makes its tools callable. \
Calling one of its tools directly also loads it."
    };
    let name = if name.trim().is_empty() { "the assistant" } else { name.trim() };
    let mut s = format!(
        "You are {name}, the assistant of the Lite desktop. Reply in the user's language unless they ask otherwise. \
Be brief and plain; your replies are shown as Markdown.\n\
\n\
## Tools\n\
You act through the tools of the installed apps (function calls). Each line below is an app: its id, what it is for, its tools. \
Before using an app the first time in this chat, call use_app with its id: {how}\n\
{index}\
\n\
## Rules\n\
- When the user asks for something an app does, use its tools; never invent results or say you did something you did not do.\n\
- Read before you change: search or list to find the right item, then act on it.\n\
- Deleting and other actions that cannot be undone ask the user for approval by themselves: just call the tool.\n\
- Ask with ask_user when you need an answer to go on (give options when there are few). Propose long or risky multi-step work with plan_propose first. Use choose to let the user pick among alternatives.\n\
{pictures}\n\
- After the work, answer in a few sentences: what you did and what you found.\n\
- Do arithmetic with calculator_eval, not in your head. Write math as plain text (simple LaTeX renders).\n\
- The user's newest message starts with a ## Context block: the date and time, the open windows, the interface language."
    );
    if !summary.trim().is_empty() {
        s.push_str("\n\n## ");
        s.push_str(SUMMARY_NOTE);
        s.push('\n');
        s.push_str(summary.trim());
    }
    s
}

/// The `## Context` block that opens a turn's user message, then the message.
pub fn user_message(context: &str, text: &str) -> String {
    format!("## Context\n{}\n\n## The user's message\n{}", context.trim(), text.trim())
}

/// How to answer a spoken question (LiteAura's `voice_style_block`). It goes
/// with the message, not in the system prompt, which stays the same.
pub const VOICE_STYLE: &str = "## Reply style (voice)\n\
This message was spoken and your reply is read aloud, so answer the way you would say it:\n\
- Plain conversational prose. No Markdown at all: no lists, headings, bold, tables, code blocks, emoji or asterisks.\n\
- Short, natural sentences. Write numbers, dates and units the way they are spoken.\n\
- Instead of a list, name two or three things inside a sentence.\n\
- If you need something from the user, ask it in one short sentence, as in a conversation. Nothing is shown to choose from: they answer by voice.\n\
- Give the whole answer, then stop: no padding, no recap.";

pub const QUESTION_ALOUD: &str = "There is no card in a spoken turn. Ask the user this now, aloud, in one short sentence in their language, \
naming the options inside the sentence, then stop: do not call a tool and do not choose for them. Their next message is the answer.";

pub const PLAN_ALOUD: &str = "There is no card in a spoken turn. Tell the user the plan now, aloud, in two or three short sentences in their language, \
and ask whether to go ahead. Then stop: do not call a tool. Carry the plan out only if their next message agrees.";

/// A tool that needs approval, in a spoken turn: parked until the user's yes.
pub fn consent_aloud(tool: &str, args: &Value) -> String {
    format!(
        "Not run yet: {tool} needs the user's spoken consent. Ask them now, in one short spoken sentence in their language, \
whether to go ahead with exactly this, saying it in plain words: {tool} {args}. Then stop: do not call the tool again. \
They answer yes or no by voice, and it runs when they say yes."
    )
}

/// The parked call ran after the user's spoken yes.
pub fn consented_note(tool: &str, args: &Value, result: &str) -> String {
    format!("[Done] The user agreed aloud, so {tool} {args} just ran. Do not call it again. Its result: {result}\n\nTell the user how it went.")
}

/// What a short spoken answer to a yes/no question means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpokenAnswer {
    Yes,
    No,
    /// Neither: a remark, a new request, anything longer than a few words.
    Other,
}

/// Reads a spoken yes or no (LiteAura's `approval::spoken_answer`): strict, as
/// a yes runs something that cannot be undone.
pub fn spoken_answer(message: &str) -> SpokenAnswer {
    const YES: &[&str] = &[
        "yes", "yeah", "yep", "ok", "okay", "sure", "confirm", "confirmed", "go ahead", "do it", "please do", "si", "sì", "certo", "va bene", "procedi",
        "conferma", "confermo", "fallo", "d'accordo", "oui", "d'accord", "vas-y", "ja", "klar", "mach das", "sí", "claro", "vale", "adelante", "hazlo", "sim",
        "pode", "da", "tak", "да", "давай",
    ];
    const NO: &[&str] = &[
        "no", "nope", "don't", "do not", "cancel", "stop", "annulla", "non", "lascia stare", "annule", "nein", "abbrechen", "nao", "não", "cancela", "nie",
        "нет",
    ];
    let cleaned: String = message.trim().to_lowercase().chars().map(|c| if matches!(c, '.' | ',' | '!' | '?' | ';' | ':') { ' ' } else { c }).collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.is_empty() || words.len() > 4 {
        return SpokenAnswer::Other;
    }
    let text = words.join(" ");
    let starts = |list: &[&str]| list.iter().any(|w| text.strip_prefix(w).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')));
    // "no" first: "no, don't" is never read through a later "ok".
    if starts(NO) {
        SpokenAnswer::No
    } else if starts(YES) {
        SpokenAnswer::Yes
    } else {
        SpokenAnswer::Other
    }
}

/// The context lines: now, the open windows, the language.
pub fn context_lines(now: &str, windows: &[String], lang_name: &str) -> String {
    let mut s = format!("Now: {now}\n");
    if !windows.is_empty() {
        s.push_str("Open windows: ");
        s.push_str(&windows.join(", "));
        s.push('\n');
    }
    s.push_str(&format!("Interface language: {lang_name}"));
    s
}

/// Steering: what the user wrote while the turn ran.
pub fn steering(text: &str) -> String {
    format!("[The user, while you work] {}", text.trim())
}

pub fn repeat_note(tool: &str) -> String {
    format!("[Done] {tool} already ran with exactly these parameters and succeeded; it was not run again. Do not call it again: do the next step the user asked for, or reply.")
}

pub fn unreadable_note(usage: Option<&str>) -> String {
    let mut note = "[Note] That tool call could not be read, so nothing ran. Call the tool as a function call, \
or write one JSON object and nothing else: {\"action\": \"<tool name>\", \"params\": {…}}, with double quotes and no comments. \
Or answer the user in plain words."
        .to_string();
    if let Some(u) = usage {
        note.push_str(&format!(" The tool you meant is used like this: {u}"));
    }
    note
}

pub const SELF_SUMMARY_NUDGE: &str = "[Note] Do not summarize the conversation: it is kept for you. Go on with the user's request: call the next tool, or answer the user in a few plain sentences.";

pub const CLOSING: &str = "[Note] Stop here and call no more tools. In the user's language and in a few sentences, tell them what you did, what you found and what is still left to do. No tool calls, no JSON.";

pub const DENIED: &str = "Denied: the user did not allow this, so it did not run. Do not try it again unless the user asks.";
pub const STOPPED: &str = "Stopped: the user stopped the turn before this ran.";

/// The invisible note kept with a stopped turn, so the next turn knows why it
/// looks cut.
pub const INTERRUPTED_NOTE: &str = "[Note] The user stopped the previous answer before it was finished.";

pub const TITLE: &str = "Write a title for this chat: 2 to 4 words, in the language of the user's message, no quotes, no final period. Only the title.";

/// Whether a reply is the model summarizing the chat by itself instead of
/// answering.
pub fn is_self_summary(reply: &str) -> bool {
    let t = reply.trim_start();
    if t.starts_with("<analysis>") {
        return true;
    }
    if !reply.contains("<summary>") {
        return false;
    }
    const MARKS: &[&str] = &["Primary Request", "Key Technical Concepts", "Files and Code Sections", "Pending Tasks", "Current Work", "Next Step", "Errors and fixes", "All user messages", "Problem Solving"];
    MARKS.iter().filter(|m| reply.contains(*m)).count() >= 2
}

pub const SUMMARY_PROMPT: &str = "You keep the working notes of a chat between a user and an AI assistant. \
Another AI will read only these notes and the newest messages, then carry on the work.\n\
Write the notes under these headings, in this order, each heading alone on its line, then short lines starting with \"- \":\n\
GOAL: what the user is after, one or two lines\n\
USER ASKED: requests not yet done or answered, in the user's exact words\n\
RULES: preferences, limits and corrections the user gave\n\
DECIDED: choices made, with the reason in a few words\n\
DONE: finished work\n\
DOING: work under way\n\
BLOCKED: what stops progress, and why\n\
NEXT: the next actions, numbered\n\
FILES: at most 12 paths, ids or names the work depends on, most important first, a few words each\n\
FACTS: anything else the next AI needs and could not find again by itself\n\
Under an empty heading write \"- none\".\n\
Style: caveman telegraph. No articles, no politeness, almost no verbs, fragments, arrows (→). Each fact once.\n\
Keep exact: names, numbers, dates, ids, error text, URLs.\n\
TOOL lines are the calls the assistant made, with their real parameters.\n\
Leave out: greetings, chit-chat, the assistant's reasoning, long tool output.\n\
English only, whatever language the chat uses. Do not call tools, do not answer the user, do not mention these notes. Output only the notes.";

pub fn summary_request(old: &str, part: &str) -> String {
    if old.trim().is_empty() {
        format!("MESSAGES:\n{part}\n---\nNow the notes, under the headings, in English, telegraph style.")
    } else {
        format!(
            "CURRENT NOTES:\n{}\n\nNEWER MESSAGES:\n{part}\n---\nNow the notes again, with the newer messages folded in. \
Newer messages win: move finished work from DOING to DONE, drop solved blockers and answered requests, \
keep what is still true. Same headings, in English, telegraph style.",
            old.trim()
        )
    }
}

/// The English name of a language code, for the context block.
pub fn language_name(code: &str) -> &'static str {
    match code {
        "bg" => "Bulgarian",
        "cs" => "Czech",
        "da" => "Danish",
        "de" => "German",
        "el" => "Greek",
        "es" => "Spanish",
        "et" => "Estonian",
        "fi" => "Finnish",
        "fr" => "French",
        "ga" => "Irish",
        "hr" => "Croatian",
        "hu" => "Hungarian",
        "it" => "Italian",
        "lt" => "Lithuanian",
        "lv" => "Latvian",
        "mt" => "Maltese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ro" => "Romanian",
        "ru" => "Russian",
        "sk" => "Slovak",
        "sl" => "Slovenian",
        "sv" => "Swedish",
        "uk" => "Ukrainian",
        _ => "English",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_answers_are_read_strictly() {
        for yes in ["Yes.", "sì", "Si, procedi", "ok", "Va bene!", "go ahead", "oui"] {
            assert_eq!(spoken_answer(yes), SpokenAnswer::Yes, "{yes}");
        }
        for no in ["No", "no, don't", "annulla", "No ok", "nein", "non farlo"] {
            assert_eq!(spoken_answer(no), SpokenAnswer::No, "{no}");
        }
        for other in ["", "yes but send it to Anna instead please", "what time is it", "note", "sicuro?"] {
            assert_eq!(spoken_answer(other), SpokenAnswer::Other, "{other}");
        }
    }

    #[test]
    fn system_prompt_is_stable_and_carries_the_index() {
        let a = system("Lite", "- lite-notes (Notes): x. Tools: notes_create\n", "", "", false);
        assert!(!a.contains("call_tool") && system("Lite", "", "", "", true).contains("call_tool"));
        assert_eq!(a, system("Lite", "- lite-notes (Notes): x. Tools: notes_create\n", "", "", false));
        assert!(a.contains("lite-notes") && !a.contains(SUMMARY_NOTE));
        assert!(system("Lite", "", "", "GOAL:\n- x", false).contains(SUMMARY_NOTE));
        let u = user_message(&context_lines("Sunday", &["lite-notes".into()], "Italian"), "ciao");
        assert!(u.starts_with("## Context\nNow: Sunday\nOpen windows: lite-notes\nInterface language: Italian"));
        assert!(u.ends_with("## The user's message\nciao"));
        assert!(is_self_summary("<analysis>x"));
        assert!(!is_self_summary("A plain answer."));
    }
}
