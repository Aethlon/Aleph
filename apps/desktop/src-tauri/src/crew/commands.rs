//! Typed Tauri commands for Crew.
//!
//! Every command is a thin adapter: resolve the saved connection (base URL +
//! decrypted token) on the Rust side, build a [`CrewClient`], call it, and hand
//! the typed result back. The webview never receives the token and never talks
//! to the HARU server itself.
//!
//! Naming: `crew_*`, mirroring the existing `scheduled_tasks_*` surface.

use haru_crew::{
    CrewAgent, CrewAgentDraft, CrewAgentPatch, CrewError, CrewFireResult, CrewServerStatus,
    CrewTask, CrewTaskAccepted, CrewTaskDraft, CrewTrigger, CrewTriggerDraft, CrewTriggerEnvelope,
    CrewTriggerPatch,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use super::settings::{self, CrewSettingsInfo};
use super::stream::CrewStreams;
use crate::agent::bots::BotProfile;

/// Build a client from the encrypted settings, or explain why it is not
/// configured. The token stays in this stack frame.
fn client(app: &AppHandle) -> Result<haru_crew::CrewClient, CrewError> {
    let settings = settings::read(app).map_err(|message| CrewError::Local { message })?;
    haru_crew::CrewClient::new(&settings.base_url, &settings.token)
}

// -- connection settings (token never returned) ------------------------------

#[tauri::command]
pub fn crew_get_settings(app: AppHandle) -> Result<CrewSettingsInfo, String> {
    settings::public_info(&app)
}

/// Save the address and, when `token` is `Some`, the token (`""` clears it).
#[tauri::command]
pub fn crew_save_settings(
    app: AppHandle,
    base_url: String,
    token: Option<String>,
) -> Result<CrewSettingsInfo, String> {
    settings::save(&app, &base_url, token.as_deref())
}

#[tauri::command]
pub fn crew_clear_token(app: AppHandle) -> Result<CrewSettingsInfo, String> {
    settings::clear_token(&app)
}

/// One authenticated list call: proves address + token before the UI trusts
/// either. A 401 is [`CrewError::Unauthorized`], not a bare status.
#[tauri::command]
pub async fn crew_check(app: AppHandle) -> Result<CrewServerStatus, CrewError> {
    client(&app)?.server_status().await
}

// -- agents ------------------------------------------------------------------

#[tauri::command]
pub async fn crew_list_agents(app: AppHandle) -> Result<Vec<CrewAgent>, CrewError> {
    client(&app)?.list_agents().await
}

#[tauri::command]
pub async fn crew_create_agent(
    app: AppHandle,
    draft: CrewAgentDraft,
) -> Result<CrewAgent, CrewError> {
    client(&app)?.create_agent(&draft).await
}

#[tauri::command]
pub async fn crew_get_agent(app: AppHandle, id: String) -> Result<CrewAgent, CrewError> {
    client(&app)?.get_agent(&id).await
}

#[tauri::command]
pub async fn crew_update_agent(
    app: AppHandle,
    id: String,
    patch: CrewAgentPatch,
) -> Result<CrewAgent, CrewError> {
    client(&app)?.update_agent(&id, &patch).await
}

#[tauri::command]
pub async fn crew_delete_agent(app: AppHandle, id: String) -> Result<bool, CrewError> {
    client(&app)?.delete_agent(&id).await
}

// -- local-to-remote sync ----------------------------------------------------

/// Outcome of pushing one local Crew profile to the configured HARU server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewSyncResult {
    /// `created` or `updated`.
    pub action: String,
    pub remote_agent_id: String,
    pub remote_name: String,
}

/// Match a remote agent by exact id first, then case-insensitive name.
fn match_remote_agent<'a>(agents: &'a [CrewAgent], bot: &BotProfile) -> Option<&'a CrewAgent> {
    let local_id = bot.id.trim();
    if !local_id.is_empty() {
        if let Some(agent) = agents.iter().find(|agent| agent.id == local_id) {
            return Some(agent);
        }
    }
    let local_name = bot.name.trim();
    if local_name.is_empty() {
        return None;
    }
    agents
        .iter()
        .find(|agent| agent.name.trim().eq_ignore_ascii_case(local_name))
}

/// The create draft only carries the public profile mapping. Memory notes,
/// tools, avatar, thread/session ids and credentials are never part of it.
fn sync_draft_from_profile(bot: &BotProfile) -> CrewAgentDraft {
    let persona = bot.persona.trim().to_string();
    CrewAgentDraft {
        name: bot.name.trim().to_string(),
        description: Some(persona.clone()),
        provider: bot
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        model: bot
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        system_prompt: Some(persona),
        cwd: Some(bot.dir.trim().to_string()),
    }
}

/// The update patch mirrors the local profile's public fields. Empty
/// provider/model values are sent as empty strings so a cleared local pin
/// clears the remote one too.
fn sync_patch_from_profile(bot: &BotProfile) -> CrewAgentPatch {
    let persona = bot.persona.trim().to_string();
    CrewAgentPatch {
        name: Some(bot.name.trim().to_string()),
        description: Some(persona.clone()),
        provider: Some(
            bot.provider
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
        ),
        model: Some(
            bot.model
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
        ),
        system_prompt: Some(persona),
        cwd: Some(bot.dir.trim().to_string()),
        status: None,
    }
}

/// Push one local Crew profile to the configured HARU server.
///
/// Matching is authoritative in Rust: exact remote id first, then a
/// case-insensitive name match. A match is updated; otherwise a new remote
/// agent is created. Connection/settings failures return a clear error before
/// any remote write is attempted.
#[tauri::command]
pub async fn crew_sync_local_bot(
    app_handle: AppHandle,
    bot_id: String,
) -> Result<CrewSyncResult, String> {
    let bot = crate::agent::bots::find_bot(&app_handle, &bot_id)?;
    let client = client(&app_handle).map_err(|error| error.to_string())?;
    let agents = client
        .list_agents()
        .await
        .map_err(|error| error.to_string())?;
    if let Some(remote) = match_remote_agent(&agents, &bot) {
        let patch = sync_patch_from_profile(&bot);
        let updated = client
            .update_agent(&remote.id, &patch)
            .await
            .map_err(|error| error.to_string())?;
        let remote_agent_id = if updated.id.trim().is_empty() {
            remote.id.clone()
        } else {
            updated.id.clone()
        };
        let remote_name = if updated.name.trim().is_empty() {
            remote.name.clone()
        } else {
            updated.name.clone()
        };
        return Ok(CrewSyncResult {
            action: "updated".to_string(),
            remote_agent_id,
            remote_name,
        });
    }
    let draft = sync_draft_from_profile(&bot);
    let created = client
        .create_agent(&draft)
        .await
        .map_err(|error| error.to_string())?;
    let remote_agent_id = created.id.trim().to_string();
    if remote_agent_id.is_empty() {
        return Err("The HARU server did not return an id for the synced agent.".to_string());
    }
    let remote_name = if created.name.trim().is_empty() {
        bot.name.trim().to_string()
    } else {
        created.name.trim().to_string()
    };
    Ok(CrewSyncResult {
        action: "created".to_string(),
        remote_agent_id,
        remote_name,
    })
}

// -- tasks -------------------------------------------------------------------

#[tauri::command]
pub async fn crew_list_tasks(app: AppHandle, agent_id: String) -> Result<Vec<CrewTask>, CrewError> {
    client(&app)?.list_tasks(&agent_id).await
}

#[tauri::command]
pub async fn crew_send_task(
    app: AppHandle,
    agent_id: String,
    draft: CrewTaskDraft,
) -> Result<CrewTaskAccepted, CrewError> {
    client(&app)?.create_task(&agent_id, &draft).await
}

#[tauri::command]
pub async fn crew_cancel_task(app: AppHandle, task_id: String) -> Result<bool, CrewError> {
    client(&app)?.cancel_task(&task_id).await
}

// -- triggers ----------------------------------------------------------------

#[tauri::command]
pub async fn crew_list_triggers(app: AppHandle) -> Result<Vec<CrewTrigger>, CrewError> {
    client(&app)?.list_triggers().await
}

#[tauri::command]
pub async fn crew_create_trigger(
    app: AppHandle,
    draft: CrewTriggerDraft,
) -> Result<CrewTriggerEnvelope, CrewError> {
    validate_trigger_draft(&draft)?;
    client(&app)?.create_trigger(&draft).await
}

#[tauri::command]
pub async fn crew_update_trigger(
    app: AppHandle,
    id: String,
    patch: CrewTriggerPatch,
) -> Result<CrewTriggerEnvelope, CrewError> {
    client(&app)?.update_trigger(&id, &patch).await
}

#[tauri::command]
pub async fn crew_delete_trigger(app: AppHandle, id: String) -> Result<bool, CrewError> {
    client(&app)?.delete_trigger(&id).await
}

#[tauri::command]
pub async fn crew_fire_trigger(app: AppHandle, id: String) -> Result<CrewFireResult, CrewError> {
    client(&app)?.fire_trigger(&id).await
}

// -- live events -------------------------------------------------------------

/// Start forwarding one agent's SSE stream to this window.
#[tauri::command]
pub fn crew_subscribe_events(
    app: AppHandle,
    streams: State<'_, CrewStreams>,
    agent_id: String,
) -> Result<(), CrewError> {
    if agent_id.trim().is_empty() {
        return Err(CrewError::Local {
            message: "Choose an agent before opening its event stream.".into(),
        });
    }
    let client = client(&app)?;
    streams.start(app, client, agent_id);
    Ok(())
}

/// Stop forwarding that agent's stream; true when one was running.
#[tauri::command]
pub fn crew_unsubscribe_events(streams: State<'_, CrewStreams>, agent_id: String) -> bool {
    streams.stop(&agent_id)
}

/// Cheap local validation so a malformed draft fails before a round-trip.
/// The server stays authoritative; this only catches what the form can know.
pub fn validate_trigger_draft(draft: &CrewTriggerDraft) -> Result<(), CrewError> {
    if draft.agent_id.trim().is_empty() {
        return Err(CrewError::Local {
            message: "A trigger needs an agent.".into(),
        });
    }
    match draft.kind.trim().to_ascii_lowercase().as_str() {
        "schedule" => match &draft.schedule {
            Some(haru_crew::CrewSchedule::Interval { every_ms }) if *every_ms >= 1_000 => Ok(()),
            Some(haru_crew::CrewSchedule::Cron { expr }) if !expr.trim().is_empty() => Ok(()),
            _ => Err(CrewError::Local {
                message:
                    "A schedule trigger needs a cron expression or an interval of at least 1s."
                        .into(),
            }),
        },
        "webhook" | "manual" => Ok(()),
        other => Err(CrewError::Local {
            message: format!("Unknown trigger kind '{other}'."),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haru_crew::CrewSchedule;

    fn draft(kind: &str) -> CrewTriggerDraft {
        CrewTriggerDraft {
            agent_id: "agent-1".into(),
            kind: kind.into(),
            ..Default::default()
        }
    }

    fn sample_bot() -> BotProfile {
        BotProfile {
            id: "bot-local-1".into(),
            name: "Release Bot".into(),
            persona: "Ship releases carefully.".into(),
            kind: "general".into(),
            provider: Some("openai".into()),
            model: Some("gpt-4o".into()),
            effort: None,
            variant: None,
            fallback_models: Vec::new(),
            dir: "C:/work/release".into(),
            thread_id: Some("thread-private".into()),
            max_turns: None,
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 2,
            last_run_at_ms: None,
            avatar: "nova-idle".into(),
            memory_enabled: true,
            memory_notes: "private memory note".into(),
            permission_level: "edits".into(),
            allowed_tools: vec!["view_file".into()],
            denied_tools: vec!["shell".into()],
        }
    }

    #[test]
    fn sync_mapping_only_sends_public_profile_fields() {
        let bot = sample_bot();
        let draft = sync_draft_from_profile(&bot);
        let draft_value = serde_json::to_value(&draft).unwrap();
        assert_eq!(draft_value["name"], "Release Bot");
        assert_eq!(draft_value["description"], "Ship releases carefully.");
        assert_eq!(draft_value["system_prompt"], "Ship releases carefully.");
        assert_eq!(draft_value["provider"], "openai");
        assert_eq!(draft_value["model"], "gpt-4o");
        assert_eq!(draft_value["cwd"], "C:/work/release");
        let draft_text = draft_value.to_string();
        for forbidden in [
            "memory_notes",
            "allowed_tools",
            "denied_tools",
            "avatar",
            "thread_id",
            "session_id",
            "private memory note",
            "thread-private",
        ] {
            assert!(
                !draft_text.contains(forbidden),
                "draft leaked {forbidden}: {draft_text}"
            );
        }

        let patch = sync_patch_from_profile(&bot);
        let patch_value = serde_json::to_value(&patch).unwrap();
        assert_eq!(patch_value["name"], "Release Bot");
        assert_eq!(patch_value["description"], "Ship releases carefully.");
        assert_eq!(patch_value["system_prompt"], "Ship releases carefully.");
        assert_eq!(patch_value["provider"], "openai");
        assert_eq!(patch_value["model"], "gpt-4o");
        assert_eq!(patch_value["cwd"], "C:/work/release");
        assert!(patch_value.get("status").is_none());
        assert!(!patch_value.to_string().contains("thread_id"));

        let mut cleared = sample_bot();
        cleared.provider = None;
        cleared.model = Some("  ".into());
        let patch_value = serde_json::to_value(sync_patch_from_profile(&cleared)).unwrap();
        assert_eq!(patch_value["provider"], "");
        assert_eq!(patch_value["model"], "");
    }

    #[test]
    fn sync_match_prefers_exact_id_then_case_insensitive_name() {
        let bot = sample_bot();
        let agents = vec![
            CrewAgent {
                id: "agent-other".into(),
                name: "release bot".into(),
                ..Default::default()
            },
            CrewAgent {
                id: "bot-local-1".into(),
                name: "Something Else".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            match_remote_agent(&agents, &bot).map(|agent| agent.id.as_str()),
            Some("bot-local-1")
        );
        let agents = vec![CrewAgent {
            id: "agent-other".into(),
            name: "  RELEASE BOT ".into(),
            ..Default::default()
        }];
        assert_eq!(
            match_remote_agent(&agents, &bot).map(|agent| agent.id.as_str()),
            Some("agent-other")
        );
        assert!(match_remote_agent(&[], &bot).is_none());
    }

    #[test]
    fn trigger_draft_validation_checks_agent_and_schedule() {
        assert!(validate_trigger_draft(&draft("manual")).is_ok());
        assert!(validate_trigger_draft(&draft("webhook")).is_ok());
        assert!(validate_trigger_draft(&draft("schedule")).is_err());
        assert!(validate_trigger_draft(&draft("nonsense")).is_err());

        let mut no_agent = draft("manual");
        no_agent.agent_id = "  ".into();
        assert!(validate_trigger_draft(&no_agent).is_err());

        let mut cron = draft("schedule");
        cron.schedule = Some(CrewSchedule::Cron {
            expr: "0 9 * * 1-5".into(),
        });
        assert!(validate_trigger_draft(&cron).is_ok());

        let mut interval = draft("schedule");
        interval.schedule = Some(CrewSchedule::Interval { every_ms: 500 });
        assert!(
            validate_trigger_draft(&interval).is_err(),
            "sub-second intervals are refused"
        );
        interval.schedule = Some(CrewSchedule::Interval { every_ms: 60_000 });
        assert!(validate_trigger_draft(&interval).is_ok());
    }
}
