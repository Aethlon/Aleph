"""Summarize a finished strict screen and cross-check its isolated EVO ledger."""
import json
import sqlite3
import sys
from pathlib import Path

report = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
db = sqlite3.connect(Path(sys.argv[2]).resolve().as_uri() + "?mode=ro", uri=True)
assert report["suite"].startswith("strict-")
assert report["maxTurns"] is None and report["taskTimeoutMs"] is None
for row in report["results"]:
    result = {k: row.get(k) for k in (
        "task", "status", "pass", "checksPassed", "elapsedMs", "turns", "tokens",
        "toolCalls", "firstStepMs", "ttftMs", "actualProvider", "actualModel", "tools",
    )}
    evidence = db.execute("""
        SELECT s.name, e.outcome, o.verdict, o.model, t.payload, e.tool_calls,
               e.context, e.had_error, s.scope
        FROM haru_evo_episodes e
        JOIN haru_evo_strategies s ON e.strategy_id=s.id
        JOIN haru_evo_outcomes o ON o.episode_id=e.id AND o.scope=s.scope
        LEFT JOIN haru_evo_traces t ON t.scope=s.scope AND t.session=e.session_id
        WHERE e.session_id=? AND e.id=?
    """, (row["sessionId"], row["evo"].get("episodeId"))).fetchall()
    result["receipts"] = len(evidence)
    snapshots = row.get("contextSnapshots", [])
    if snapshots:
        history = [s["sectionBytes"]["history"] for s in snapshots]
        result["snapshot_count"] = len(snapshots)
        result["history_bytes_first_peak_last"] = [history[0], max(history), history[-1]]
        result["first_sections"] = snapshots[0]["sectionBytes"]
    if len(evidence) == 1:
        strategy, outcome, verdict, model, raw, calls, context, error, scope = evidence[0]
        result.update(strategy=strategy, outcome=outcome, verdict=verdict,
                      model_matches=model == row["actualModel"] == "iceman-contributor-free",
                      verdict_matches=(verdict == "passed") == row["pass"],
                      ledger_calls=calls, classification=context, had_error=error)
        trace = json.loads(raw) if raw else {}
        turns = trace.get("turns", [])
        if turns:
            sizes = [t["system_bytes"] for t in turns]
            result.update(traced=len(turns), system_bytes_first_peak_last=[sizes[0], max(sizes), sizes[-1]],
                          impact_bytes=sum(t["impact_bytes"] for t in turns),
                          hint_count=len(trace["paths"]), hint_edits=sum(trace["paths"].values()),
                          compacted=sum(t["compacted"] for t in turns),
                          no_progress_turns=sum(t["no_progress"] > 0 for t in turns),
                          requested_tools=sum(t["tools"] for t in turns))
            if all(t["tokens"] is not None for t in turns):
                result["traced_tokens"] = sum(t["tokens"] for t in turns)
        result["supervisor"] = db.execute("""
            SELECT job,status FROM haru_evo_supervisor_jobs WHERE scope=? ORDER BY created_at_ms
        """, (scope,)).fetchall()
    try:
        verification = json.loads(row["verification"])
        result["failed_groups"] = [label for label, _ in verification["issues"]]
        result["groups"] = verification["groups"]
    except (ValueError, TypeError, KeyError):
        result["verification_unavailable"] = True
    print(json.dumps(result))
