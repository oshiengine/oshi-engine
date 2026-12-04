//! `oshi log` (the message log) and `oshi debug` (debug mode).

use chrono::{DateTime, Local, Utc};
use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::Api;
use crate::commands::{print_json, s};

#[derive(Subcommand)]
pub enum LogCmd {
    /// Every message in and out, newest last
    Messages {
        /// User id
        #[arg(long)]
        user: Option<String>,
        /// telegram, web, novel, ...
        #[arg(long)]
        platform: Option<String>,
        /// Chat id
        #[arg(long)]
        chat: Option<String>,
        /// in, out or engine
        #[arg(long)]
        direction: Option<String>,
        /// Only messages with this text
        #[arg(long)]
        search: Option<String>,
        /// Leave out notes and notices the engine made
        #[arg(long)]
        hide_engine: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Subcommand)]
pub enum DebugCmd {
    /// Turn debug mode on: prompts, answers, tool calls and her decisions are recorded
    On,
    /// Turn debug mode off
    Off,
    /// Whether it is on and how much it keeps
    Status,
    /// Print entries as they come, until Ctrl-C
    Tail {
        /// Groups or kinds, comma separated: llm, tool, scheduler, life, ...
        #[arg(long)]
        kind: Option<String>,
        /// Start with the last N entries
        #[arg(long, default_value_t = 20)]
        last: usize,
        /// Print each entry's body too
        #[arg(long)]
        body: bool,
    },
    /// One entry with its body, as JSON
    Show { id: i64 },
    /// Delete the whole debug log
    Clear,
}

fn q(v: &str) -> String {
    url::form_urlencoded::byte_serialize(v.as_bytes()).collect()
}

fn local(at: &str) -> String {
    at.parse::<DateTime<Utc>>()
        .map(|t| t.with_timezone(&Local).format("%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|_| at.to_string())
}

fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

pub async fn log(api: &Api, c: LogCmd) -> anyhow::Result<()> {
    match c {
        LogCmd::Messages {
            user,
            platform,
            chat,
            direction,
            search,
            hide_engine,
            limit,
        } => {
            let mut url = format!("/v1/logs/messages?limit={}", limit.clamp(1, 500));
            for (k, v) in [
                ("user", user),
                ("platform", platform),
                ("chat", chat),
                ("direction", direction),
                ("q", search),
            ] {
                if let Some(v) = v {
                    url.push_str(&format!("&{k}={}", q(&v)));
                }
            }
            if hide_engine {
                url.push_str("&hide_engine=true");
            }
            let v: Value = api.get(&url).await?;
            let list = v["messages"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("{}", oshi_i18n::t("cli-log-empty"));
            }
            for m in list.iter().rev() {
                let arrow = match s(m, "/direction").as_str() {
                    "in" => "→",
                    "out" => "←",
                    _ => "·",
                };
                let who = match s(m, "/direction").as_str() {
                    "out" => oshi_i18n::t("cli-log-her"),
                    "engine" => oshi_i18n::t("cli-log-engine"),
                    _ => s(m, "/user_name"),
                };
                let text: String = s(m, "/content")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                println!(
                    "{}  {:<9} {arrow} {:<16} {}",
                    local(&s(m, "/created_at")),
                    s(m, "/platform"),
                    who,
                    text
                );
            }
        }
    }
    Ok(())
}

fn print_status(v: &Value) {
    let on = v["enabled"].as_bool().unwrap_or(false);
    println!(
        "{}",
        oshi_i18n::t(if on { "cli-debug-on" } else { "cli-debug-off" })
    );
    if v["locked"].as_bool().unwrap_or(false) {
        println!("{}", oshi_i18n::t("cli-debug-locked"));
    }
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-debug-size",
            &[
                ("entries", &s(v, "/entries")),
                ("mb", &mb(v["db_bytes"].as_u64().unwrap_or(0))),
                ("files", &s(v, "/files")),
                ("files_mb", &mb(v["files_bytes"].as_u64().unwrap_or(0))),
                ("dir", &s(v, "/dir")),
            ]
        )
    );
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-debug-caps",
            &[("days", &s(v, "/days")), ("mb", &s(v, "/max_mb"))]
        )
    );
    let dropped = v["dropped"].as_u64().unwrap_or(0);
    if dropped > 0 {
        println!(
            "{}",
            oshi_i18n::ta("cli-debug-dropped", &[("n", &dropped.to_string())])
        );
    }
}

fn print_entry(e: &Value) {
    println!(
        "{:>7}  {}  {:<18} {}",
        s(e, "/id"),
        local(&s(e, "/at")),
        s(e, "/kind"),
        s(e, "/summary")
    );
}

pub async fn debug(api: &Api, c: DebugCmd) -> anyhow::Result<()> {
    match c {
        DebugCmd::On | DebugCmd::Off => {
            let on = matches!(c, DebugCmd::On);
            let v: Value = api.put("/v1/debug", &json!({ "enabled": on })).await?;
            print_status(&v);
            if on {
                println!("{}", oshi_i18n::t("cli-debug-holds-text"));
            }
        }
        DebugCmd::Status => print_status(&api.get("/v1/debug").await?),
        DebugCmd::Show { id } => print_json(&api.get(&format!("/v1/debug/entries/{id}")).await?),
        DebugCmd::Clear => {
            let v: Value = api.delete("/v1/debug/entries").await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-debug-cleared", &[("n", &s(&v, "/removed"))])
            );
        }
        DebugCmd::Tail { kind, last, body } => {
            let filter = kind.map(|k| format!("&kind={}", q(&k))).unwrap_or_default();
            let first: Value = api
                .get(&format!(
                    "/v1/debug/entries?limit={}{filter}",
                    last.clamp(1, 1000)
                ))
                .await?;
            if !first["enabled"].as_bool().unwrap_or(false) {
                println!("{}", oshi_i18n::t("cli-debug-off"));
            }
            let mut newest: i64 = 0;
            let show = |list: &[Value], newest: &mut i64| -> Vec<i64> {
                let mut ids = Vec::new();
                for e in list {
                    print_entry(e);
                    let id = e["id"].as_i64().unwrap_or(0);
                    *newest = (*newest).max(id);
                    ids.push(id);
                }
                ids
            };
            let mut list = first["entries"].as_array().cloned().unwrap_or_default();
            list.reverse();
            let ids = show(&list, &mut newest);
            if body {
                for id in ids {
                    print_json(&api.get(&format!("/v1/debug/entries/{id}")).await?);
                }
            }
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(1500)) => {}
                }
                let v: Value = api
                    .get(&format!(
                        "/v1/debug/entries?after={newest}&limit=500{filter}"
                    ))
                    .await?;
                let mut list = v["entries"].as_array().cloned().unwrap_or_default();
                list.reverse();
                let ids = show(&list, &mut newest);
                if body {
                    for id in ids {
                        print_json(&api.get(&format!("/v1/debug/entries/{id}")).await?);
                    }
                }
            }
        }
    }
    Ok(())
}
