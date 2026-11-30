//! Commands the engine answers itself on platform chats. `/help` lists
//! them; like `/link`, neither the command nor the answer is stored.

use oshi_core::Result;
use oshi_core::command::CommandInfo;
use oshi_core::message::{InboundMessage, Receipt, ReceiptStatus};
use oshi_store::users;

use crate::Engine;

struct Spec {
    name: &'static str,
    /// i18n key of the arguments, if the command takes any.
    args: Option<&'static str>,
    /// i18n key of the description.
    description: &'static str,
}

/// The commands `/help` lists, in order.
const COMMANDS: &[Spec] = &[
    Spec {
        name: "help",
        args: None,
        description: "engine-command-help",
    },
    Spec {
        name: "link",
        args: Some("engine-command-link-args"),
        description: "engine-command-link",
    },
];

/// Names that answer with the command list.
const HELP_NAMES: &[&str] = &["help", "commands", "info"];

/// The command a message starts with, lowercased: `help` for `/Help@SomeBot`.
fn command_name(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.strip_prefix('/')?;
    let name = word.split('@').next().unwrap_or_default();
    (!name.is_empty()).then(|| name.to_lowercase())
}

/// `/help`, `/commands` or `/info`, with or without `@bot` and more text.
pub(crate) fn is_help(text: &str) -> bool {
    command_name(text).is_some_and(|n| HELP_NAMES.contains(&n.as_str()))
}

impl Engine {
    /// The commands with descriptions in `locale`, or in the default locale.
    pub fn commands(&self, locale: Option<&str>) -> Vec<CommandInfo> {
        let i18n = oshi_i18n::global();
        let default = self.config().locale.default;
        let locale = Some(locale.unwrap_or(&default));
        COMMANDS
            .iter()
            .map(|c| CommandInfo {
                command: c.name.into(),
                args: c.args.map(|k| i18n.t(locale, k)).unwrap_or_default(),
                description: i18n.t(locale, c.description),
            })
            .collect()
    }

    /// Answers `/help` with the command list, in the sender's language
    /// when the account belongs to someone.
    pub(crate) async fn help(&self, msg: &InboundMessage) -> Result<Receipt> {
        let (platform, ext) = (msg.platform.clone(), msg.sender.id.clone());
        let user = self
            .inner
            .db
            .call(move |c| users::find_by_identity(c, &platform, &ext))
            .await?;
        let cfg = self.config();
        let locale = user.map_or(cfg.locale.default.clone(), |u| u.locale);
        let i18n = oshi_i18n::global();
        let mut text = i18n.t(Some(&locale), "engine-help-title");
        for c in self.commands(Some(&locale)) {
            text.push_str("\n/");
            text.push_str(&c.command);
            if !c.args.is_empty() {
                text.push(' ');
                text.push_str(&c.args);
            }
            text.push_str(" - ");
            text.push_str(&c.description);
        }
        text.push_str("\n\n");
        text.push_str(&i18n.t_args(
            Some(&locale),
            "engine-help-footer",
            &[("name", cfg.character.name.as_str())],
        ));
        Ok(Receipt {
            status: ReceiptStatus::Ignored,
            chat_id: None,
            message_id: None,
            user_id: None,
            notice: Some(text),
            answer: true,
        })
    }
}
