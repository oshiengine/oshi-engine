//! `oshi contact`: the people she knows.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::Api;
use crate::commands::{edit_text, print_json, s};

#[derive(Subcommand)]
pub enum ContactCmd {
    /// Everyone she knows: users first, then the people of her life
    List {
        /// Only names, other names or relations with this
        query: Option<String>,
        /// Only users
        #[arg(long, conflicts_with = "people")]
        users: bool,
        /// Only people who are not users
        #[arg(long)]
        people: bool,
    },
    /// One contact as JSON, by id or name
    Show { who: String },
    /// Add someone from her life who is not a user
    Add {
        name: String,
        /// Who they are to her: friend, sister, coworker
        #[arg(long)]
        relation: Option<String>,
        /// How she knows them
        #[arg(long)]
        how: Option<String>,
        /// Where they live, in words
        #[arg(long)]
        lives: Option<String>,
        /// A place id as their home
        #[arg(long)]
        place: Option<String>,
        /// MM-DD or YYYY-MM-DD
        #[arg(long)]
        birthday: Option<String>,
        /// Another name she uses for them (repeat for more)
        #[arg(long = "alias")]
        aliases: Vec<String>,
    },
    /// Edit her notes about someone in $EDITOR
    Notes { who: String },
    /// What her look-up tool answers about someone, as the owner or --as a user
    Lookup {
        name: String,
        /// User id of the person asking
        #[arg(long = "as")]
        as_user: Option<String>,
    },
    /// Delete someone who is not a user (users go with `oshi user remove`)
    Remove { who: String },
}

/// The contact `who` names: an id, or one name.
async fn resolve(api: &Api, who: &str) -> anyhow::Result<Value> {
    if who.parse::<oshi_core::ids::ContactId>().is_ok() {
        return api.get(&format!("/v1/contacts/{who}")).await;
    }
    let q = url::form_urlencoded::byte_serialize(who.as_bytes()).collect::<String>();
    let list: Value = api.get(&format!("/v1/contacts?q={q}")).await?;
    let list = list.as_array().cloned().unwrap_or_default();
    let exact: Vec<&Value> = list
        .iter()
        .filter(|k| s(k, "/name").eq_ignore_ascii_case(who.trim()))
        .collect();
    match (exact.as_slice(), list.as_slice()) {
        ([one], _) => Ok((*one).clone()),
        ([], [one]) => Ok(one.clone()),
        ([], []) => anyhow::bail!(oshi_i18n::ta("cli-contact-not-found", &[("who", who)])),
        _ => {
            let names: Vec<String> = list
                .iter()
                .map(|k| format!("{} ({})", s(k, "/name"), s(k, "/id")))
                .collect();
            anyhow::bail!(oshi_i18n::ta(
                "cli-contact-many",
                &[("who", who), ("list", &names.join(", "))]
            ))
        }
    }
}

pub async fn contact(api: &Api, c: ContactCmd) -> anyhow::Result<()> {
    match c {
        ContactCmd::List {
            query,
            users,
            people,
        } => {
            let mut url = String::from("/v1/contacts?");
            if users {
                url.push_str("kind=users&");
            } else if people {
                url.push_str("kind=people&");
            }
            if let Some(q) = query {
                url.push_str("q=");
                url.push_str(
                    &url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>(),
                );
            }
            let list: Value = api.get(&url).await?;
            let list = list.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("{}", oshi_i18n::t("cli-contact-empty"));
            }
            for k in list {
                let apps: Vec<String> = k["apps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| s(a, "/platform"))
                    .collect();
                let who = if k["user_id"].is_string() {
                    s(&k, "/role")
                } else {
                    oshi_i18n::t("cli-contact-person")
                };
                println!(
                    "{}  {:<8} {:<24} {:<20} {}",
                    s(&k, "/id"),
                    who,
                    s(&k, "/name"),
                    s(&k, "/relation"),
                    apps.join(" ")
                );
            }
        }
        ContactCmd::Show { who } => print_json(&resolve(api, &who).await?),
        ContactCmd::Add {
            name,
            relation,
            how,
            lives,
            place,
            birthday,
            aliases,
        } => {
            let body = json!({
                "name": name, "relation": relation, "how_met": how, "home_text": lives,
                "home_place": place, "birthday": birthday, "aliases": aliases,
            });
            let v: Value = api.post("/v1/contacts", &body).await?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-contact-added",
                    &[("name", &s(&v, "/name")), ("id", &s(&v, "/id"))]
                )
            );
        }
        ContactCmd::Notes { who } => {
            let k = resolve(api, &who).await?;
            let id = s(&k, "/id");
            let cur: Value = api.get(&format!("/v1/contacts/{id}/notes")).await?;
            let text = edit_text(&s(&cur, "/text"))?;
            let _: Value = api
                .put(
                    &format!("/v1/contacts/{id}/notes"),
                    &json!({ "text": text }),
                )
                .await?;
            println!("{}", oshi_i18n::t("cli-contact-notes-saved"));
        }
        ContactCmd::Lookup { name, as_user } => {
            let mut url = format!(
                "/v1/contacts/lookup?name={}",
                url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>()
            );
            if let Some(u) = as_user {
                url.push_str(&format!("&as={u}"));
            }
            let v: Value = api.get(&url).await?;
            println!("{}", s(&v, "/text"));
        }
        ContactCmd::Remove { who } => {
            let k = resolve(api, &who).await?;
            if k["user_id"].is_string() {
                anyhow::bail!(oshi_i18n::t("cli-contact-is-user"));
            }
            let _: Value = api
                .delete(&format!("/v1/contacts/{}", s(&k, "/id")))
                .await?;
            println!("{}", oshi_i18n::t("cli-contact-removed"));
        }
    }
    Ok(())
}
