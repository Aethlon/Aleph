//! Desktop access to the shared multi-agent orchestration contract.
//!
//! The roster and the deterministic DAG come from `haru-orchestrator`, the same
//! crate the headless server uses. The existing `run_orchestrated_plan` command
//! remains the executor for retrieval plans; this module is the roster/plan
//! surface the agent window uses to show Vanta's team.

use haru_orchestrator::{AgentInfo, Orchestrator, PlanKind};

/// The twelve-agent roster with tier, write access, tools and mandate.
#[tauri::command]
pub fn orchestration_roster() -> Vec<AgentInfo> {
    haru_orchestrator::roster_info()
}

/// Build and validate the deterministic DAG for a goal.
#[tauri::command]
pub fn orchestration_plan(goal: String, kind: Option<String>) -> Result<serde_json::Value, String> {
    let goal = goal.trim();
    if goal.is_empty() {
        return Err("goal is required".to_string());
    }
    let kind = match kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => PlanKind::parse(raw)
            .ok_or_else(|| "kind must be feature, bug, research, review or general".to_string())?,
        None => PlanKind::General,
    };
    let plan = haru_orchestrator::plan(goal, kind);
    let orchestrator = Orchestrator::new(plan).map_err(|error| error.to_string())?;
    Ok(serde_json::json!({
        "plan": orchestrator.plan(),
        "summary": orchestrator.summary(),
        "ready": orchestrator.ready().iter().map(|item| item.id.clone()).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_has_every_role() {
        let roster = orchestration_roster();
        assert_eq!(roster.len(), 12);
        assert_eq!(roster[0].name, "Vanta");
    }

    #[test]
    fn plan_rejects_an_unknown_kind() {
        assert!(orchestration_plan("x".to_string(), Some("nope".to_string())).is_err());
    }

    #[test]
    fn feature_plan_has_seven_items_and_one_ready_item() {
        let value =
            orchestration_plan("add search".to_string(), Some("feature".to_string())).unwrap();
        assert_eq!(value["summary"]["total"], 7);
        assert_eq!(value["ready"][0], "vanta-plan");
    }
}
