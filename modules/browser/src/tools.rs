//! The tools she gets, and the text she reads when they cannot run.

use oshi_core::module::ModuleTool;
use serde_json::json;

pub const WEB_SEARCH: &str = "web_search";
pub const READ_PAGE: &str = "read_page";

/// Feature that must be on for the user. The engine already knows it
/// (off by default); the module declares it too.
pub const FEATURE: &str = oshi_core::feature::BROWSER;

pub fn specs() -> Vec<ModuleTool> {
    vec![
        ModuleTool {
            name: WEB_SEARCH.into(),
            description: "Look something up on the internet. Use it whenever someone asks you to look something up, or asks about news, results, prices, facts or anything you do not know for sure, instead of guessing. You get titles, links and short snippets.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "What to search for, a few words"},
                    "recent": {"type": "boolean", "description": "Only recent pages, for news and things happening now"}
                },
                "required": ["query"]
            }),
            feature: Some(FEATURE.into()),
        },
        ModuleTool {
            name: READ_PAGE.into(),
            description: "Open a web page and read its text: a link from your search results or one someone sent you. Use it when the snippets are not enough or someone asks what a page says.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": {"type": "string", "description": "Full address of the page"},
                    "focus": {"type": "string", "description": "A few words for the part you care about, if the page is long"}
                },
                "required": ["url"]
            }),
            feature: Some(FEATURE.into()),
        },
    ]
}

/// Texts handed back when a call does not run. The engine puts "That did
/// not work: " in front of them.
pub mod say {
    pub const NO_QUERY: &str = "There was nothing to search for.";
    pub const NO_URL: &str = "That is not a web address you can open.";
    pub const SEARCH_OFF: &str = "Web search is not set up, so you cannot search right now.";
    pub const SEARCH_FAILED: &str = "The search did not load right now.";
    pub const BUSY: &str = "You are already looking something up; finish that first.";
    pub const TOO_SLOW: &str = "It took too long to load.";
    pub const PRIVATE: &str =
        "That address is not on the public internet, so you cannot open it from your phone.";
    pub const PDF: &str = "That link is a PDF file, and you can only read web pages.";
    pub const EMPTY: &str = "The page loaded but has no text you can read.";
    pub const UNKNOWN_TOOL: &str = "That is not something you can do.";
}
