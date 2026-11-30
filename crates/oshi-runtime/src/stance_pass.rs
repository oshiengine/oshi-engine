//! Stance pass, run before each reply.
//!
//! The newest user message is scanned for questions and affirmations that
//! call for her opinion. She rates each one from 0 to 10 *before* writing
//! the reply, so the rating is not bent by the wish to please. Ratings are
//! locked for a while (see `oshi-stance`). The reply prompt then lists the
//! related positions, and adds a firm reminder when the user pushes back
//! on a locked one.

use oshi_core::feature;
use oshi_core::text::truncate_chars;
use oshi_core::user::User;
use oshi_stance::{RateOutcome, RateRequest};

use crate::Engine;

pub(crate) async fn run(
    engine: &Engine,
    user: &User,
    platform: &str,
    latest: &str,
    context: &str,
) -> String {
    let cfg = engine.config();
    if !cfg.stance.enabled
        || !engine.feature_enabled(user, feature::STANCE)
        || latest.trim().is_empty()
    {
        return String::new();
    }
    let now = engine.now();
    if !oshi_stance::invites_opinion(latest) {
        // Nothing to rate, but earlier positions on the same subject still count.
        let Ok(ledger) = engine.inner.stances.lock() else {
            return String::new();
        };
        let relevant = ledger.relevant(Some(user.id), latest, None, cfg.stance.max_in_prompt);
        return oshi_stance::prompt_block(&relevant, now);
    }
    let llm = engine.llm();
    let persona = truncate_chars(&engine.personality_for_prompt(), 1500);
    let system = match engine.inner.prompts.raw("stance_extract") {
        Some(custom) => custom.to_string(),
        None => oshi_stance::extraction_instructions().to_string(),
    };
    let system = format!(
        "{system}\n\nYou are rating as {name}. Her personality:\n{persona}\n\nHow she feels right now: {mood}",
        name = cfg.character.name,
        mood = engine.emotion().describe(),
    );
    let prompt = format!(
        "Recent conversation:\n{context}\n\nLatest message from {}:\n{latest}",
        user.display_name
    );
    let extracted = match llm.background.complete_json(&system, &prompt).await {
        Ok(v) => oshi_stance::parse_extraction(&v.to_string()).unwrap_or_default(),
        Err(e) => {
            tracing::debug!(error = %e, "stance extraction failed");
            Vec::new()
        }
    };
    let mut extracted: Vec<_> = extracted.into_iter().take(3).collect();
    if extracted.is_empty() {
        return String::new();
    }

    // Rate again without the user's message: only her persona and the bare
    // statements, so pressure in the message cannot bend the score.
    let rating_system = format!(
        "{}\n\nYou are {name}.\n{persona}\n\nHow you feel right now: {mood}",
        oshi_stance::rating_instructions(),
        name = cfg.character.name,
        mood = engine.emotion().describe(),
    );
    let list = extracted
        .iter()
        .enumerate()
        .map(|(i, e)| format!("{}. {}", i + 1, e.statement))
        .collect::<Vec<_>>()
        .join("\n");
    if let Ok(v) = llm.background.complete_json(&rating_system, &list).await
        && let Ok(rated) = oshi_stance::parse_extraction(&v.to_string())
        && rated.len() == extracted.len()
    {
        for (item, r) in extracted.iter_mut().zip(rated) {
            item.score = r.score;
            if !r.reason.trim().is_empty() {
                item.reason = r.reason;
            }
        }
    }

    let embedder = llm.embedding.clone();
    let embed = |text: String| {
        let embedder = embedder.clone();
        async move {
            match embedder {
                Some(e) => e.embed_one(&text).await.ok(),
                None => None,
            }
        }
    };
    let mut items = Vec::new();
    for item in extracted {
        let v = embed(item.statement.clone()).await;
        items.push((item, v));
    }
    let latest_vec = embed(latest.to_string()).await;

    let emotion = engine.emotion();
    let modifier = oshi_emotion::stubbornness_modifier(&emotion);
    let stubbornness = cfg.character.stubbornness;
    let Ok(mut ledger) = engine.inner.stances.lock() else {
        return String::new();
    };
    let mut locked_hit = None;
    for (item, v) in items {
        let outcome = ledger.rate(
            RateRequest {
                user_id: Some(user.id),
                statement: item.statement,
                kind: item.kind,
                score: item.score,
                reason: item.reason,
                platform: Some(platform.to_string()),
                embedding: v,
            },
            &emotion,
            stubbornness,
            modifier,
            now,
        );
        if let RateOutcome::Locked { stance, .. } = outcome {
            locked_hit = Some(stance);
        }
    }
    if let Err(e) = ledger.save() {
        tracing::warn!(error = %e, "stance ledger save failed");
    }
    let relevant = ledger.relevant(
        Some(user.id),
        latest,
        latest_vec.as_deref(),
        cfg.stance.max_in_prompt,
    );
    let mut block = oshi_stance::prompt_block(&relevant, now);
    if oshi_stance::pushback_detected(latest) {
        let target = locked_hit.or_else(|| {
            relevant
                .iter()
                .find(|(s, _)| s.is_locked(now))
                .map(|(s, _)| (*s).clone())
        });
        if let Some(s) = target {
            block.push_str("\n\n");
            block.push_str(&oshi_stance::pushback_block(&s, now));
        }
    }
    block
}
