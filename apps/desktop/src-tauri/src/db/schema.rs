use rusqlite::Connection;

pub fn initialize_all_tables(conn: &Connection) -> Result<(), String> {
    conn.execute("PRAGMA foreign_keys = ON", [])
        .map_err(|e| e.to_string())?;

    // ── Chat tables (from chat.db) ──────────────────────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS chat_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            command TEXT,
            status TEXT,
            timestamp INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    let _ = conn.execute("ALTER TABLE chat_history ADD COLUMN output TEXT", []);
    let _ = conn.execute("ALTER TABLE chat_history ADD COLUMN exit_code INTEGER", []);
    let _ = conn.execute("ALTER TABLE chat_history ADD COLUMN activities TEXT", []);
    // Conversations belong to a HARU session. Existing rows remain readable as
    // legacy project history, while every new message is isolated by session.
    let _ = conn.execute("ALTER TABLE chat_history ADD COLUMN session_id TEXT", []);
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_chat_history_session ON chat_history(session_id, id)",
        [],
    );

    conn.execute(
        "CREATE TABLE IF NOT EXISTS pilot_memory (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    // Both bounded readers order by recency (`get_all_memory`,
    // `search_memory`'s candidate window); the primary key alone cannot serve
    // that order.
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_pilot_memory_updated ON pilot_memory(updated_at DESC)",
        [],
    )
    .ok();

    conn.execute(
        "CREATE TABLE IF NOT EXISTS durable_session_events (
            seq_id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            event_type TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            timestamp_ms INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── Index tables (from index.db) ────────────────────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS files (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT UNIQUE NOT NULL,
            size INTEGER NOT NULL,
            modified INTEGER NOT NULL,
            language TEXT NOT NULL,
            content_hash TEXT,
            ast_hash TEXT,
            last_indexed_at INTEGER
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    let _ = conn.execute("ALTER TABLE files ADD COLUMN content_hash TEXT", []);
    let _ = conn.execute("ALTER TABLE files ADD COLUMN ast_hash TEXT", []);
    let _ = conn.execute("ALTER TABLE files ADD COLUMN last_indexed_at INTEGER", []);

    // ── HARU Memory System v2 Tables ─────────────────────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS relation_cache (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            source_file TEXT NOT NULL,
            target_file TEXT NOT NULL,
            relation_type TEXT NOT NULL,
            version INTEGER NOT NULL DEFAULT 1,
            updated_at INTEGER NOT NULL,
            UNIQUE(source_file, target_file, relation_type)
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS patterns (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            category TEXT NOT NULL,
            description TEXT NOT NULL,
            example_snippet TEXT,
            confidence REAL DEFAULT 0.8,
            occurrence_count INTEGER DEFAULT 1,
            scope TEXT DEFAULT 'workspace',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS constraints (
            id TEXT PRIMARY KEY,
            rule TEXT NOT NULL,
            reason TEXT NOT NULL,
            scope TEXT NOT NULL,
            severity TEXT NOT NULL DEFAULT 'hard',
            active INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS ranking_weights (
            repo_path TEXT PRIMARY KEY,
            weights_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS symbols (

            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            line INTEGER NOT NULL,
            col INTEGER NOT NULL,
            end_line INTEGER NOT NULL DEFAULT 0,
            end_col INTEGER NOT NULL DEFAULT 0,
            ast_kind TEXT NOT NULL DEFAULT 'unknown',
            importance_score REAL NOT NULL DEFAULT 0.0,
            container TEXT
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    let mut has_end_line = false;
    let mut has_end_col = false;
    let mut has_ast_kind = false;
    let mut has_importance_score = false;
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(symbols)")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let col_name: String = row.get(1).map_err(|e| e.to_string())?;
            match col_name.as_str() {
                "end_line" => has_end_line = true,
                "end_col" => has_end_col = true,
                "ast_kind" => has_ast_kind = true,
                "importance_score" => has_importance_score = true,
                _ => {}
            }
        }
    }
    if !has_end_line {
        let _ = conn.execute(
            "ALTER TABLE symbols ADD COLUMN end_line INTEGER NOT NULL DEFAULT 0",
            [],
        );
    }
    if !has_end_col {
        let _ = conn.execute(
            "ALTER TABLE symbols ADD COLUMN end_col INTEGER NOT NULL DEFAULT 0",
            [],
        );
    }
    if !has_ast_kind {
        let _ = conn.execute(
            "ALTER TABLE symbols ADD COLUMN ast_kind TEXT NOT NULL DEFAULT 'unknown'",
            [],
        );
    }
    if !has_importance_score {
        let _ = conn.execute(
            "ALTER TABLE symbols ADD COLUMN importance_score REAL NOT NULL DEFAULT 0.0",
            [],
        );
    }

    conn.execute(
        "CREATE TABLE IF NOT EXISTS imports (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
            source TEXT NOT NULL,
            name TEXT NOT NULL,
            resolved_path TEXT
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    // Older workspaces predate exact local-module resolution. Keep those rows
    // readable; they will be upgraded naturally the next time their file changes.
    let _ = conn.execute("ALTER TABLE imports ADD COLUMN resolved_path TEXT", []);

    conn.execute(
        "CREATE TABLE IF NOT EXISTS references_table (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            symbol_id INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
            file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
            line INTEGER NOT NULL,
            col INTEGER NOT NULL,
            confidence REAL DEFAULT 1.0
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.execute(
        "ALTER TABLE references_table ADD COLUMN confidence REAL DEFAULT 1.0",
        [],
    );

    conn.execute(
        "CREATE TABLE IF NOT EXISTS summaries (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_id INTEGER UNIQUE NOT NULL REFERENCES files(id) ON DELETE CASCADE,
            content TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS session_metadata (
            id            TEXT PRIMARY KEY,
            cwd           TEXT NOT NULL,
            shell         TEXT,
            title         TEXT NOT NULL DEFAULT 'Terminal',
            tab_type      TEXT NOT NULL DEFAULT 'terminal',
            cols          INTEGER NOT NULL DEFAULT 120,
            rows          INTEGER NOT NULL DEFAULT 30,
            created_at    INTEGER NOT NULL,
            last_active   INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS memory_embeddings (
            key         TEXT NOT NULL,
            chunk_index INTEGER NOT NULL DEFAULT 0,
            chunk_text  TEXT NOT NULL,
            terms       TEXT NOT NULL DEFAULT '',
            source_hash TEXT,
            updated_at  INTEGER NOT NULL,
            PRIMARY KEY (key, chunk_index)
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    let mut has_source_hash = false;
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(memory_embeddings)")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let col_name: String = row.get(1).map_err(|e| e.to_string())?;
            if col_name == "source_hash" {
                has_source_hash = true;
            }
        }
    }
    if !has_source_hash {
        let _ = conn.execute(
            "ALTER TABLE memory_embeddings ADD COLUMN source_hash TEXT",
            [],
        );
    }

    conn.execute(
        "CREATE TABLE IF NOT EXISTS context_history (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            role        TEXT NOT NULL,
            content     TEXT NOT NULL,
            token_count INTEGER NOT NULL DEFAULT 0,
            step_index  INTEGER NOT NULL DEFAULT 0,
            task_id     TEXT,
            created_at  INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── Memory tables (from memory.db) ──────────────────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS knowledge_facts (
            id TEXT PRIMARY KEY,
            key TEXT NOT NULL UNIQUE,
            value TEXT NOT NULL,
            confidence REAL NOT NULL DEFAULT 1.0,
            source TEXT,
            related_symbols TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS decisions (
            id TEXT PRIMARY KEY,
            decision TEXT NOT NULL,
            reason TEXT NOT NULL,
            alternatives TEXT,
            outcome TEXT,
            confidence REAL NOT NULL DEFAULT 0.0,
            related_facts TEXT,
            session_id TEXT,
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS plans (
            id TEXT PRIMARY KEY,
            goal TEXT NOT NULL,
            task_type TEXT NOT NULL,
            steps TEXT NOT NULL,
            risk TEXT,
            verification TEXT,
            success_count INTEGER NOT NULL DEFAULT 0,
            failure_count INTEGER NOT NULL DEFAULT 0,
            last_used_at INTEGER,
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS execution_records (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            duration_ms INTEGER NOT NULL,
            success INTEGER NOT NULL,
            error_message TEXT,
            retry_count INTEGER NOT NULL DEFAULT 0,
            input_summary TEXT,
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS semantic_embeddings (
            id TEXT PRIMARY KEY,
            content TEXT NOT NULL,
            embedding BLOB NOT NULL,
            content_type TEXT NOT NULL,
            source_id TEXT,
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS conversation_summaries (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL UNIQUE,
            summary TEXT NOT NULL,
            key_topics TEXT,
            message_count INTEGER NOT NULL,
            compressed_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── New tables ──────────────────────────────────────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS symbol_dependencies (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            source_symbol_id INTEGER REFERENCES symbols(id) ON DELETE CASCADE,
            target_symbol_id INTEGER REFERENCES symbols(id) ON DELETE CASCADE,
            source_file_id INTEGER REFERENCES files(id) ON DELETE CASCADE,
            target_file_id INTEGER REFERENCES files(id) ON DELETE CASCADE,
            relation TEXT NOT NULL,
            strength REAL DEFAULT 1.0,
            confidence REAL DEFAULT 1.0,
            UNIQUE(source_symbol_id, target_symbol_id, relation)
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // Legacy column migration for workspaces indexed before confidence existed.
    let _ = conn.execute(
        "ALTER TABLE symbol_dependencies ADD COLUMN confidence REAL DEFAULT 1.0",
        [],
    );

    conn.execute(
        "CREATE TABLE IF NOT EXISTS impact_map (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            symbol_id INTEGER REFERENCES symbols(id) ON DELETE CASCADE,
            file_id INTEGER REFERENCES files(id) ON DELETE CASCADE,
            impact_type TEXT NOT NULL,
            depth INTEGER NOT NULL,
            UNIQUE(symbol_id, file_id, impact_type)
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // Cycle annotations from the Tarjan SCC pass (dependency_builder). A
    // symbol appears here iff it belongs to a strongly-connected component
    // with more than one member.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS graph_cycles (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            symbol_id INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
            cycle_id INTEGER NOT NULL,
            UNIQUE(cycle_id, symbol_id)
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_graph_cycles_symbol ON graph_cycles(symbol_id)",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS context_usage_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT,
            message_index INTEGER,
            system_tokens INTEGER DEFAULT 0,
            dependency_map_tokens INTEGER DEFAULT 0,
            symbol_sig_tokens INTEGER DEFAULT 0,
            memory_tokens INTEGER DEFAULT 0,
            file_content_tokens INTEGER DEFAULT 0,
            conversation_tokens INTEGER DEFAULT 0,
            input_tokens INTEGER DEFAULT 0,
            output_tokens INTEGER DEFAULT 0,
            cached_tokens INTEGER DEFAULT 0,
            reasoning_tokens INTEGER DEFAULT 0,
            cost_usd REAL DEFAULT 0.0,
            model TEXT,
            provider TEXT,
            retrieval_ms INTEGER DEFAULT 0,
            llm_ms INTEGER DEFAULT 0,
            total_ms INTEGER DEFAULT 0,
            tool_calls_count INTEGER DEFAULT 0,
            tool_calls_cost_usd REAL DEFAULT 0.0,
            answerability_score REAL DEFAULT 0.0,
            quality_score REAL DEFAULT 0.0,
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS cost_budgets (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            max_cost_usd REAL NOT NULL,
            max_tokens INTEGER,
            alert_threshold_pct REAL DEFAULT 80.0,
            created_at INTEGER NOT NULL,
            active INTEGER DEFAULT 1
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS code_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
            symbol_id INTEGER REFERENCES symbols(id) ON DELETE SET NULL,
            parent_context TEXT NOT NULL DEFAULT '',
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL,
            content TEXT NOT NULL,
            content_hash TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE VIRTUAL TABLE IF NOT EXISTS code_fts USING fts5(
            path,
            container,
            name,
            content,
            tokenize='trigram'
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── Sub-agent orchestration tables ────────────────────────────────────
    // Cached, reusable repo snapshot so sub-agents never re-explore the tree.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS repo_snapshots (
            project_id TEXT PRIMARY KEY,
            built_at INTEGER NOT NULL,
            file_count INTEGER NOT NULL DEFAULT 0,
            symbol_count INTEGER NOT NULL DEFAULT 0,
            payload_json TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // Durable sub-agent task records (spawn → run → result + memory commit).
    conn.execute(
        "CREATE TABLE IF NOT EXISTS sub_agent_tasks (
            sub_agent_id TEXT PRIMARY KEY,
            parent_session_id TEXT NOT NULL,
            goal_description TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'research',
            status TEXT NOT NULL DEFAULT 'Pending',
            context_bundle_json TEXT,
            target_files TEXT NOT NULL DEFAULT '[]',
            result_json TEXT,
            error TEXT,
            turns_used INTEGER NOT NULL DEFAULT 0,
            max_turns INTEGER NOT NULL DEFAULT 20,
            depth INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            completed_at_ms INTEGER
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // Additive migration for databases created before delegation depth existed.
    // Best-effort like the other ALTERs in this module: on a fresh DB the column
    // already exists and the statement is a no-op error that is deliberately
    // ignored. Legacy rows read back as depth 0.
    let _ = conn.execute(
        "ALTER TABLE sub_agent_tasks ADD COLUMN depth INTEGER NOT NULL DEFAULT 0",
        [],
    );

    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_sub_agent_parent ON sub_agent_tasks(parent_session_id)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_sub_agent_status ON sub_agent_tasks(status)",
        [],
    )
    .ok();

    // -- Knowledge graph tables: DROPPED -----------------------------------
    // `graph_nodes`, `graph_edges`, `graph_communities` and `graph_node_cycles`
    // were filled by `memory/graph` — a `graphify` port with its own extractor,
    // deduper, Louvain and SCC storage. The graph is now the Vanta index
    // (`vanta_files` / `vanta_symbols` / `vanta_edges`, served by
    // `vanta::graph`), so these four tables have no writer and no reader.
    //
    // They are dropped rather than left empty: on a large repository they were
    // the biggest thing in the file, and an unused table is a liability somebody
    // will eventually query. The drop is best-effort and runs on every
    // connection, so it costs one catalogue lookup per table after the first
    // time and needs no migration step. `graph_cycles` is a *different* table —
    // the indexer's `symbol_id`-keyed cycle store — and is untouched.
    for table in [
        "graph_node_cycles",
        "graph_communities",
        "graph_edges",
        "graph_nodes",
    ] {
        // A failure here means the table could not be dropped, which is a
        // nuisance and not a correctness problem: nothing reads it any more.
        if let Err(e) = conn.execute(&format!("DROP TABLE IF EXISTS {table}"), []) {
            tracing::debug!("schema: dropping {table} failed: {e}");
        }
    }
    for index in [
        "idx_graph_nodes_scope",
        "idx_graph_nodes_community",
        "idx_graph_edges_src",
        "idx_graph_edges_dst",
        "idx_graph_edges_dst_scope",
        "idx_graph_edges_src_scope",
        "idx_graph_nodes_community_scope",
        "idx_graph_communities_project",
        "idx_graph_node_cycles_node",
        "idx_graph_node_cycles_project",
    ] {
        let _ = conn.execute(&format!("DROP INDEX IF EXISTS {index}"), []);
    }

    // ── Durable event log (SSE replay via Last-Event-ID) ──────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS agent_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_agent_events_session ON agent_events(session_id, seq)",
        [],
    )
    .ok();
    // Project history loads chat turns by kind, and the durable runs projection
    // scans by thread. Both were table scans on a long-lived project.
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_agent_events_kind_session ON agent_events(kind, session_id, seq)",
        [],
    )
    .ok();

    // ── Durable harness turn claims ──────────────────────────────────────
    // One write-ahead row per active harness turn: the transcript the run
    // would send, plus the stage it reached (`provider` = no tool has run,
    // `tools` = the workspace may be half-changed). `harness_recover_turns`
    // reserves/orphans active rows, resumes only `provider` ones, and surfaces
    // proven `review` ones as retryable; explicit Stop rows are `stopped`, and
    // legacy `interrupted` rows stay view-only.
    // The DDL lives beside its query API in `agent::turn_claims` so the unit
    // tests create exactly the table the app creates; this call also applies
    // the additive column migration for older project databases.
    crate::agent::turn_claims::ensure_schema(conn).map_err(|e| e.to_string())?;

    // ── Durable per-agent mailbox ────────────────────────────────────────
    // Project-scoped admission/lease/fence rows for agent messages. The DDL
    // lives beside its API in `agent::mailbox` so the unit tests create exactly
    // the tables the app creates.
    crate::agent::mailbox::ensure_schema(conn).map_err(|e| e.to_string())?;

    // ── Durable background job records ────────────────────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS background_jobs (
            id TEXT PRIMARY KEY,
            job_type TEXT NOT NULL,
            title TEXT NOT NULL,
            status TEXT NOT NULL,
            started_at INTEGER NOT NULL,
            completed_at INTEGER,
            output TEXT,
            error TEXT,
            metadata TEXT
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_background_jobs_status ON background_jobs(status)",
        [],
    )
    .ok();

    conn.execute(
        "CREATE TABLE IF NOT EXISTS directory_merkle_cache (
            dir_path TEXT PRIMARY KEY,
            merkle_hash TEXT NOT NULL,
            file_count INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── The staged indexing pipeline ──────────────────────────────────────
    //
    // One row per stage, per project — the project database *is* the project
    // scope, so no key is needed. `input` is the fingerprint of whatever the
    // stage's completion is a claim *about* (the tree digest for `index`, the
    // tree digest for `symbols`, the index shape for `graph`), and it is the
    // whole of the resume rule: a stage counts as done only when its status says
    // so AND its `input` still matches. A `running` row is never trusted — see
    // `vanta::pipeline`.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS haru_pipeline_stages (
            stage      TEXT PRIMARY KEY,
            status     TEXT NOT NULL,
            input      TEXT NOT NULL DEFAULT '',
            revision   INTEGER NOT NULL DEFAULT 0,
            started_ms INTEGER NOT NULL DEFAULT 0,
            updated_ms INTEGER NOT NULL DEFAULT 0,
            detail     TEXT
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_haru_pipeline_stages_status ON haru_pipeline_stages(status)",
        [],
    ).ok();

    // The graph stage's output: one persisted derivation per project, keyed on the
    // index shape it was computed from so a stale row is a miss rather than a
    // wrong answer. Written whole and read whole, which is what makes it atomic —
    // SQLite gives that for a single statement.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS haru_graph_snapshots (
            dir_key      TEXT PRIMARY KEY,
            files        INTEGER NOT NULL,
            symbols      INTEGER NOT NULL,
            edges        INTEGER NOT NULL,
            revision     INTEGER NOT NULL,
            built_ms     INTEGER NOT NULL,
            payload_json TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── Indexes ─────────────────────────────────────────────────────────
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_files_path ON files(path)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_imports_file ON imports(file_id)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_imports_resolved_path ON imports(resolved_path)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_references_symbol ON references_table(symbol_id)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_context_task ON context_history(task_id)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_knowledge_key ON knowledge_facts(key)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_knowledge_confidence ON knowledge_facts(confidence)",
        [],
    )
    .ok();
    // `list_recent` (the Knowledge view) and the preference listing both order
    // by `updated_at`; without this every page sorts the whole table.
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_knowledge_updated ON knowledge_facts(updated_at DESC)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_decisions_confidence ON decisions(confidence)",
        [],
    )
    .ok();
    // Both listings are ordered reads (`ORDER BY created_at DESC`,
    // `ORDER BY last_used_at DESC`); without these the whole table is sorted
    // on every memory overview or unified search.
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_decisions_created ON decisions(created_at DESC)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_plans_goal ON plans(goal)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_plans_last_used ON plans(last_used_at DESC)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_plans_success ON plans(success_count)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_execution_session ON execution_records(session_id)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_execution_tool ON execution_records(tool_name)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_semantic_type ON semantic_embeddings(content_type)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_conversation_session ON conversation_summaries(session_id)",
        [],
    )
    .ok();
    conn.execute("CREATE INDEX IF NOT EXISTS idx_symbol_deps_source ON symbol_dependencies(source_symbol_id)", []).ok();
    conn.execute("CREATE INDEX IF NOT EXISTS idx_symbol_deps_target ON symbol_dependencies(target_symbol_id)", []).ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_impact_symbol ON impact_map(symbol_id)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_impact_file ON impact_map(file_id)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_context_usage_session ON context_usage_log(session_id)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_context_usage_model ON context_usage_log(model)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_cost_budgets_scope ON cost_budgets(scope)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_code_chunks_file ON code_chunks(file_id)",
        [],
    )
    .ok();

    // -- Deeper memory activation (domains) ------------------------------
    conn.execute(
        "CREATE TABLE IF NOT EXISTS memory_domains (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            parent_id INTEGER REFERENCES memory_domains(id),
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_memory_domains_name ON memory_domains(name)",
        [],
    )
    .ok();

    // Entity links to domains; entity_kind is free-form ('constraint',
    // 'knowledge', 'episode', ...) and entity_id is the row id in that table.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS memory_domain_membership (
            entity_kind TEXT NOT NULL,
            entity_id TEXT NOT NULL,
            domain_id INTEGER NOT NULL REFERENCES memory_domains(id) ON DELETE CASCADE,
            UNIQUE(entity_kind, entity_id, domain_id)
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_mem_domain_membership_entity ON memory_domain_membership(entity_kind, entity_id)",
        [],
    ).ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_mem_domain_membership_domain ON memory_domain_membership(domain_id)",
        [],
    ).ok();

    // -- Vanta world tables -------------------------------------------------
    // `vanta-core` declares eighteen `vanta_*` tables. `vanta-index` creates the
    // nine index-side ones in its own store file; the nine world-side ones
    // (agents, tasks, claims, rules, events, queries, query deps, grammars,
    // activity) have no creator anywhere, so a restart currently loses every
    // agent, claim, rule and event the world observed. They live here — in the
    // project database, beside the harness state that reads them — so a claim and
    // the session that took it are written in one place.
    //
    // `init_vanta_tables` is `CREATE ... IF NOT EXISTS` plus a `PRAGMA
    // table_info`-guarded column migration: safe on every connection checkout,
    // and additive only. It creates tables; it never alters one that exists.
    crate::vanta::schema::init_vanta_tables(conn).map_err(|e| e.to_string())?;

    Ok(())
}

/// Tables for the user-global (cross-project) database, e.g. shared memory.
pub fn initialize_global_tables(conn: &Connection) -> Result<(), String> {
    conn.execute("PRAGMA foreign_keys = ON", [])
        .map_err(|e| e.to_string())?;

    // ── Shared memory (user-centric, cross-project) ───────────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS shared_memories (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            source_project_id TEXT NOT NULL,
            source_project_path TEXT,
            visibility TEXT NOT NULL DEFAULT 'draft',
            tags TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            approved_at INTEGER
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_shared_mem_visibility ON shared_memories(visibility)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_shared_mem_scope ON shared_memories(scope)",
        [],
    )
    .ok();
    // `propose` dedupes on (scope, title) and every listing orders by
    // created_at, so both get an index instead of a table walk.
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_shared_mem_scope_title ON shared_memories(scope, title)",
        [],
    )
    .ok();
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_shared_mem_created ON shared_memories(created_at DESC)",
        [],
    )
    .ok();

    // ── Saved permission rules (user-persisted allow/deny) ─────────────────
    conn.execute(
        "CREATE TABLE IF NOT EXISTS permission_rules (
            id TEXT PRIMARY KEY,
            action TEXT NOT NULL,
            resource TEXT NOT NULL,
            effect TEXT NOT NULL,
            scope TEXT NOT NULL DEFAULT 'global',
            created_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_perm_rules_action ON permission_rules(action)",
        [],
    )
    .ok();

    // ── Workspaces (global, repo-independent scopes) ───────────────────────
    // `default` is seeded by `projects::ensure_default_workspace`; bots and
    // general chat threads use it when no repository is selected.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS haru_workspaces (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            path TEXT NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── Provider credentials (unified store for agent endpoint resolution) ─
    conn.execute(
        "CREATE TABLE IF NOT EXISTS provider_credentials (
            provider TEXT PRIMARY KEY,
            api_key TEXT,
            base_url TEXT,
            model TEXT,
            thinking_mode TEXT,
            thinking_level TEXT,
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // ── Durable instruction revisions ──────────────────────────────────────
    // Thread instruction state and `instructions` markers live in this global
    // database and reference content-addressed layer hashes; the text those
    // hashes name is stored here so a revision survives a restart.
    crate::agent::instructions::durable::ensure_schema(conn).map_err(|e| e.to_string())?;

    Ok(())
}
