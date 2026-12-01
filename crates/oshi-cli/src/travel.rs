//! `oshi place` and `oshi travel`: places she knows and travel times.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::Api;
use crate::commands::{print_json, s};

#[derive(Subcommand)]
pub enum PlaceCmd {
    /// Every place she knows
    List,
    /// One place as JSON
    Show {
        id: String,
    },
    /// Add a place: real with --address or --lat/--lon, made up with --x/--y
    Add {
        #[arg(long)]
        name: String,
        /// Made from the name when missing
        #[arg(long)]
        id: Option<String>,
        /// Looked up on the router when --lat/--lon are missing
        #[arg(long)]
        address: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        lat: Option<f64>,
        #[arg(long, allow_hyphen_values = true)]
        lon: Option<f64>,
        /// Made-up place: metres east of the board's centre
        #[arg(long, allow_hyphen_values = true)]
        x: Option<f64>,
        /// Made-up place: metres south of the board's centre
        #[arg(long, allow_hyphen_values = true)]
        y: Option<f64>,
        /// home or work
        #[arg(long)]
        role: Option<String>,
        /// Contact or user id whose home this is (with --role home)
        #[arg(long, alias = "user")]
        contact: Option<String>,
    },
    /// Put a novel scene at a place
    Scene {
        scene: String,
        place: String,
    },
    Remove {
        id: String,
    },
}

pub async fn place(api: &Api, c: PlaceCmd) -> anyhow::Result<()> {
    match c {
        PlaceCmd::List => {
            let list: Value = api.get("/v1/places").await?;
            let list = list.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("{}", oshi_i18n::t("cli-place-empty"));
            }
            for p in list {
                let role = match (s(&p, "/role").as_str(), p["contact"].is_string()) {
                    ("home", true) => oshi_i18n::t("cli-place-their-home"),
                    ("home", false) => oshi_i18n::t("cli-place-home"),
                    ("work", _) => oshi_i18n::t("cli-place-work"),
                    _ => String::new(),
                };
                let at = if s(&p, "/kind") == "fictional" {
                    format!("x {} y {}", s(&p, "/x"), s(&p, "/y"))
                } else {
                    s(&p, "/address")
                };
                println!(
                    "{:<24} {:<24} {:<10} {:<10} {at}",
                    s(&p, "/id"),
                    s(&p, "/name"),
                    s(&p, "/kind"),
                    role
                );
            }
        }
        PlaceCmd::Show { id } => {
            let v: Value = api.get(&format!("/v1/places/{id}")).await?;
            print_json(&v);
        }
        PlaceCmd::Add {
            name,
            id,
            address,
            lat,
            lon,
            x,
            y,
            role,
            contact,
        } => {
            let fictional = x.is_some() || y.is_some();
            let (mut lat, mut lon, mut address) = (lat, lon, address.unwrap_or_default());
            if !fictional && (lat.is_none() || lon.is_none()) {
                let what = if address.trim().is_empty() {
                    name.clone()
                } else {
                    address.clone()
                };
                let found: Value = api
                    .get(&format!(
                        "/v1/travel/geocode?q={}",
                        url::form_urlencoded::byte_serialize(what.as_bytes()).collect::<String>()
                    ))
                    .await?;
                let Some(m) = found.as_array().and_then(|a| a.first()) else {
                    anyhow::bail!(oshi_i18n::ta("cli-place-not-found", &[("what", &what)]));
                };
                lat = m["lat"].as_f64();
                lon = m["lon"].as_f64();
                if address.trim().is_empty() {
                    address = s(m, "/address");
                }
                println!(
                    "{}",
                    oshi_i18n::ta("cli-place-found", &[("address", &s(m, "/address"))])
                );
            }
            let body = json!({
                "id": id, "name": name,
                "kind": if fictional { "fictional" } else { "real" },
                "address": address, "lat": lat, "lon": lon, "x": x, "y": y,
                "role": role, "contact": contact,
            });
            let v: Value = api.post("/v1/places", &body).await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-place-added", &[("id", &s(&v, "/id"))])
            );
        }
        PlaceCmd::Scene { scene, place } => {
            let mut v: Value = api.get(&format!("/v1/scenes/{scene}")).await?;
            if let Some(o) = v.as_object_mut() {
                o.remove("background_url");
                o.remove("background_night_url");
                o.insert("place".into(), json!(place));
            }
            let _: Value = api.put(&format!("/v1/scenes/{scene}"), &v).await?;
            println!("{}", oshi_i18n::t("cli-scene-saved"));
        }
        PlaceCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/places/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-place-removed"));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum TravelCmd {
    /// How long a trip takes and how she would go
    Route {
        /// Where to: a place id or name, or an address
        to: String,
        /// Where from; her current place when missing
        #[arg(long)]
        from: Option<String>,
        /// walk, bike, motorbike, car, transit or taxi
        #[arg(long)]
        mode: Option<String>,
        /// HH:MM or an RFC 3339 time
        #[arg(long)]
        at: Option<String>,
        /// Print the full answer as JSON
        #[arg(long)]
        json: bool,
    },
    /// Look up an address or a name
    Find { text: String },
    /// Lookups used today
    Usage,
}

pub async fn travel(api: &Api, c: TravelCmd) -> anyhow::Result<()> {
    match c {
        TravelCmd::Route {
            to,
            from,
            mode,
            at,
            json,
        } => {
            let v: Value = api
                .post(
                    "/v1/travel/route",
                    &json!({"to": to, "from": from, "mode": mode, "depart_at": at}),
                )
                .await?;
            if json {
                print_json(&v);
            } else {
                println!("{}", s(&v, "/text"));
            }
        }
        TravelCmd::Find { text } => {
            let found: Value = api
                .get(&format!(
                    "/v1/travel/geocode?q={}",
                    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>()
                ))
                .await?;
            for m in found.as_array().into_iter().flatten() {
                println!(
                    "{:<10} {:>10.5} {:>10.5}  {}",
                    s(m, "/kind"),
                    m["lat"].as_f64().unwrap_or_default(),
                    m["lon"].as_f64().unwrap_or_default(),
                    s(m, "/address")
                );
            }
        }
        TravelCmd::Usage => {
            let v: Value = api.get("/v1/travel").await?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-travel-usage",
                    &[
                        ("used", &s(&v, "/requests_today")),
                        ("max", &s(&v, "/max_requests_per_day")),
                        ("router", &s(&v, "/router_url")),
                    ]
                )
            );
        }
    }
    Ok(())
}
