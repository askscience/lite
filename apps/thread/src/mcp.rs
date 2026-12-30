//! `lite-thread --mcp`: the assistant's hand on the screen, over MCP on stdin and stdout
//! (docs/mcp.md). `board_show`: a title and what to show; the thread draws it. `web_search`: the web (search.rs).

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_thread_core::board::{Board, FORMAT, KINDS, MOST};
use serde_json::{json, Value};

use crate::NAME;

/// When a board is the answer. It goes in the assistant's system prompt with a question
/// from the thread, always the same, so that a service keeps it.
pub fn rules() -> String {
    format!(
        "## The screen\n\
The user asks from the Lite thread, where an answer can be a board of widgets instead of a text. When the request is about something with \
parts worth seeing together (a trip, a dinner, a plan, something to learn, a project, costs), call the tool board_show at once (no use_app \
before it), then reply with ONE plain sentence of at most 90 characters that adds what the board does not say. \
When the user's own data is needed, read it first with the apps' tools; never invent it. \
Prices, opening hours, timetables, events, news and whatever changes with time are not in your memory: look them up first with web_search ({{\"query\": \"...\"}}), in one to three searches, \
and open a result with browser_read (when that tool exists) if its few lines are not enough. \
A widget with such facts says where they are from: \"from\": \"<site>\"; for a figure you did not find, \"from\": \"<the word for estimate, in the user's language>\". \
For a plain question, or when a sentence is enough, answer in one or two plain sentences without a board.\n{}",
        how()
    )
}

/// What is on the screen now, with a question asked from a board.
pub fn note(board: &Board) -> String {
    format!("On the screen now:\n{}\nIf the request changes it, call board_show with the whole board as it becomes, keeping word for word what stays the same.", board.json())
}

/// With a question from the first screen: a fact becomes light there.
pub fn first_screen(now: &str) -> String {
    format!(
        "The user asks from the first screen, which shows an answer as light: one picture of dots, a figure, a title, a line. Unless you call board_show, \
call light_show once right before your reply (no use_app before it), in the user's language: \"scene\", the nearest of: {}; \"number\", the one figure that answers, 6 characters at most \
(\"9:35\", \"13°\", \"3/8\"), or \"\"; \"title\", the answer in 40 characters at most; \"line\", in 90 at most, what else matters; \"found\": false when you looked for it and it is not there. \
Then reply with the same in one or two plain sentences.\n\
On that screen now (use it when it is enough, without asking the user what it says):\n{now}",
        crate::signs::SCENES.join(", ")
    )
}

fn how() -> String {
    format!("board_show takes \"title\" (three to six words for the whole; what there is to say goes in your answer), \"point\" (one to three words that name this step) and \"show\": 4 to 7 widgets ({MOST} at most), the most important first, each {{\"<kind>\": <data>, \"title\": \"<two to four words>\"}}, everything in the user's language. The kinds:\n{FORMAT}")
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(NAME, env!("CARGO_PKG_VERSION")).title("Screen");
    match lite_mcp::serve_stdio(&info, &format!("A board is what the user sees instead of a window. Lite draws it: say what to show, never how.\n{}", how()), vec![show(), light(), web()]) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{NAME}: mcp: {e}");
            1
        }
    }
}

fn show() -> Tool {
    let kinds: serde_json::Map<String, Value> = KINDS.iter().map(|k| (k.1.to_string(), json!({}))).chain([("title".to_string(), json!({ "type": "string" })), ("unit".to_string(), json!({ "type": "string" })), ("from".to_string(), json!({ "type": "string" }))]).collect();
    Tool::new("board_show", |a| {
        let board = Board::read(a).map_err(|e| ToolError::new(format!("{e}. Nothing was shown: correct it and call board_show again.")))?;
        let point = a.param_str("point").unwrap_or_default();
        let msg = json!({ "point": point, "board": board.json() }).to_string();
        if msg.len() > 15_000 {
            return Err(ToolError::new("The board is too long: use fewer words."));
        }
        if !lite_core::bus::send(NAME, &format!("board {msg}")) {
            return Err(ToolError::new("The thread is not on the screen: answer in words."));
        }
        Ok(json!({ "shown": board.show.len() }))
    })
    .title("Show a board")
    .description("Shows the user a board of widgets on the thread, or the present one changed. The kinds of widgets are in the app's rules.")
    .schema(json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "point": { "type": "string" },
            "show": { "type": "array", "minItems": 1, "maxItems": MOST, "items": { "type": "object", "properties": kinds } }
        },
        "required": ["title", "show"]
    }))
}

fn light() -> Tool {
    Tool::new("light_show", |a| {
        let s = |k: &str, most: usize| a.param_str(k).unwrap_or_default().trim().chars().take(most).collect::<String>();
        let title = s("title", 80);
        if title.is_empty() {
            return Err(ToolError::new("title required"));
        }
        let msg = json!({ "scene": s("scene", 20), "number": s("number", 7), "title": title, "line": s("line", 180), "found": a.get("found").and_then(Value::as_bool) != Some(false) });
        if !lite_core::bus::send(NAME, &format!("light {msg}")) {
            return Err(ToolError::new("The first screen is not there: answer in words."));
        }
        Ok(json!({ "shown": true }))
    })
    .title("Show an answer as light")
    .description("Shows a short answer on the first screen: a scene of dots, a figure, a title and a line. Only for questions asked from there.")
    .schema(json!({
        "type": "object",
        "properties": {
            "scene": { "type": "string", "enum": crate::signs::SCENES },
            "number": { "type": "string" },
            "title": { "type": "string" },
            "line": { "type": "string" },
            "found": { "type": "boolean" }
        },
        "required": ["scene", "title"]
    }))
}

fn web() -> Tool {
    Tool::new("web_search", |a| {
        let query = a.param_str("query").map(|q| q.trim().chars().take(300).collect::<String>()).filter(|q| !q.is_empty()).ok_or_else(|| ToolError::new("query required"))?;
        crate::search::answer(&query).map_err(ToolError::new)
    })
    .title("Search the web")
    .description("Searches the web and returns the first results: title, site, address and a few lines of each. For current facts: prices, opening hours, timetables, events, news.")
    .read_only()
    .open_world()
    .schema(json!({ "type": "object", "properties": { "query": { "type": "string", "description": "The words to search for, in the language that finds most." } }, "required": ["query"] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_hold_the_format_and_the_note_the_board() {
        let b = Board::parse(r#"{"title": "Three days", "show": [{"note": "a"}]}"#).unwrap();
        assert!(rules().contains("\"weather\"") && rules().len() < 3500, "{}", rules().len());
        assert!(note(&b).contains("Three days"));
        let first = first_screen("Rain | 11°");
        assert!(first.contains("rain, moon") && first.ends_with("11°") && first.len() < 1100, "{}", first.len());
    }
}
