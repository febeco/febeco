-- Febeco Local Context Vault Schema (SQLite WAL)
-- Local-First Personal Data Flywheel storage for Dual-Pilot browsing.
-- Privacy Tiers:
--   0 = Tier 0 (LocalRaw: never leaves device)
--   1 = Tier 1 (LocalDerived: local by default, optional user-key E2EE sync)
--   2 = Tier 2 (AnonymizedShareable: zero-PII structural pattern, explicit opt-in only)

PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;

-- 1. Context Sessions (Axis 1: Session & Rhythm)
CREATE TABLE IF NOT EXISTS context_sessions (
  session_id TEXT PRIMARY KEY,
  started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  ended_at TEXT,
  pilot_mode TEXT NOT NULL DEFAULT 'foreground_human'
    CHECK (pilot_mode IN ('foreground_human', 'background_agent', 'dual_pilot')),
  expert_kind TEXT NOT NULL DEFAULT 'pure'
    CHECK (expert_kind IN ('pure', 'media', 'social', 'agent_turbo')),
  primary_category TEXT NOT NULL DEFAULT 'general',
  active_tab_count INTEGER NOT NULL DEFAULT 1 CHECK (active_tab_count >= 0),
  privacy_tier INTEGER NOT NULL DEFAULT 0 CHECK (privacy_tier IN (0, 1, 2)),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_context_sessions_started_at
  ON context_sessions (started_at DESC);
CREATE INDEX IF NOT EXISTS idx_context_sessions_category
  ON context_sessions (primary_category, pilot_mode);

-- 2. Taste Transitions (Axis 2: Domain / Category Transition Graph)
CREATE TABLE IF NOT EXISTS taste_transitions (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL REFERENCES context_sessions(session_id) ON DELETE CASCADE,
  from_category TEXT NOT NULL,
  to_category TEXT NOT NULL,
  from_host_hash TEXT NOT NULL,
  to_host_hash TEXT NOT NULL,
  transition_kind TEXT NOT NULL DEFAULT 'organic_click'
    CHECK (transition_kind IN ('organic_click', 'tab_switch', 'recommendation', 'search', 'agent_handoff')),
  dwell_before_ms INTEGER NOT NULL DEFAULT 0 CHECK (dwell_before_ms >= 0),
  privacy_tier INTEGER NOT NULL DEFAULT 1 CHECK (privacy_tier IN (0, 1, 2)),
  occurred_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_taste_transitions_session
  ON taste_transitions (session_id, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_taste_transitions_edge
  ON taste_transitions (from_category, to_category, transition_kind);

-- 3. Attention Signals (Axis 3: Foreground Immersion & Interruption)
CREATE TABLE IF NOT EXISTS attention_signals (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL REFERENCES context_sessions(session_id) ON DELETE CASCADE,
  category TEXT NOT NULL,
  host_hash TEXT NOT NULL,
  expert_kind TEXT NOT NULL DEFAULT 'pure'
    CHECK (expert_kind IN ('pure', 'media', 'social', 'agent_turbo')),
  active_dwell_ms INTEGER NOT NULL DEFAULT 0 CHECK (active_dwell_ms >= 0),
  passive_dwell_ms INTEGER NOT NULL DEFAULT 0 CHECK (passive_dwell_ms >= 0),
  media_play_ms INTEGER NOT NULL DEFAULT 0 CHECK (media_play_ms >= 0),
  scroll_depth_pct REAL NOT NULL DEFAULT 0.0
    CHECK (scroll_depth_pct >= 0.0 AND scroll_depth_pct <= 100.0),
  interaction_count INTEGER NOT NULL DEFAULT 0 CHECK (interaction_count >= 0),
  interruption_count INTEGER NOT NULL DEFAULT 0 CHECK (interruption_count >= 0),
  privacy_tier INTEGER NOT NULL DEFAULT 1 CHECK (privacy_tier IN (0, 1, 2)),
  recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_attention_signals_session
  ON attention_signals (session_id, recorded_at DESC);
CREATE INDEX IF NOT EXISTS idx_attention_signals_category
  ON attention_signals (category, recorded_at DESC);

-- 4. Tooling Recipes (Axis 4a: Reusable Personal Automation Recipes)
CREATE TABLE IF NOT EXISTS tooling_recipes (
  recipe_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  category TEXT NOT NULL,
  target_host_pattern TEXT NOT NULL,
  trigger_kind TEXT NOT NULL DEFAULT 'manual'
    CHECK (trigger_kind IN ('voice', 'manual', 'proactive', 'schedule')),
  steps_json TEXT NOT NULL DEFAULT '[]',
  input_schema_json TEXT NOT NULL DEFAULT '{}',
  requires_approval INTEGER NOT NULL DEFAULT 1 CHECK (requires_approval IN (0, 1)),
  privacy_tier INTEGER NOT NULL DEFAULT 1 CHECK (privacy_tier IN (0, 1, 2)),
  run_count INTEGER NOT NULL DEFAULT 0 CHECK (run_count >= 0),
  success_count INTEGER NOT NULL DEFAULT 0 CHECK (success_count >= 0),
  avg_elapsed_ms REAL NOT NULL DEFAULT 0.0 CHECK (avg_elapsed_ms >= 0.0),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  last_run_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_tooling_recipes_category
  ON tooling_recipes (category, trigger_kind);
CREATE INDEX IF NOT EXISTS idx_tooling_recipes_usage
  ON tooling_recipes (run_count DESC, updated_at DESC);

-- 5. Delegation Events (Axis 4b: Background AI Execution & Action Firewall Logs)
CREATE TABLE IF NOT EXISTS delegation_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL REFERENCES context_sessions(session_id) ON DELETE CASCADE,
  recipe_id TEXT REFERENCES tooling_recipes(recipe_id) ON DELETE SET NULL,
  task_category TEXT NOT NULL,
  host_pattern TEXT NOT NULL,
  status TEXT NOT NULL
    CHECK (status IN ('queued', 'running', 'needs_human', 'approved', 'completed', 'failed', 'cancelled')),
  firewall_decision TEXT NOT NULL DEFAULT 'not_required'
    CHECK (firewall_decision IN ('auto_allowed', 'human_approved', 'human_denied', 'not_required')),
  steps_count INTEGER NOT NULL DEFAULT 0 CHECK (steps_count >= 0),
  elapsed_ms INTEGER NOT NULL DEFAULT 0 CHECK (elapsed_ms >= 0),
  saved_estimate_ms INTEGER NOT NULL DEFAULT 0 CHECK (saved_estimate_ms >= 0),
  error_code TEXT,
  privacy_tier INTEGER NOT NULL DEFAULT 0 CHECK (privacy_tier IN (0, 1, 2)),
  occurred_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_delegation_events_session
  ON delegation_events (session_id, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_delegation_events_recipe
  ON delegation_events (recipe_id, status);
CREATE INDEX IF NOT EXISTS idx_delegation_events_category
  ON delegation_events (task_category, status);

-- 6. Category Immersion Score View
-- Computes a 0..100 immersion score per content category from local attention signals:
--   - 50% active dwell ratio (active / (active + passive))
--   - 25% media engagement ratio (min(media_play / active, 1.0))
--   - 25% average scroll depth normalized to 0..1
--   - minus interruption penalty (up to 30 pts based on avg interruptions per signal)
CREATE VIEW IF NOT EXISTS v_category_immersion_score AS
SELECT
  category,
  COUNT(DISTINCT session_id) AS session_count,
  COUNT(*) AS signal_count,
  SUM(active_dwell_ms) AS total_active_dwell_ms,
  SUM(passive_dwell_ms) AS total_passive_dwell_ms,
  SUM(media_play_ms) AS total_media_play_ms,
  ROUND(AVG(scroll_depth_pct), 2) AS avg_scroll_depth_pct,
  SUM(interaction_count) AS total_interactions,
  SUM(interruption_count) AS total_interruptions,
  ROUND(
    CAST(SUM(active_dwell_ms) AS REAL) /
    CASE
      WHEN SUM(active_dwell_ms + passive_dwell_ms) > 0
      THEN SUM(active_dwell_ms + passive_dwell_ms)
      ELSE 1
    END,
    4
  ) AS active_ratio,
  ROUND(
    MAX(
      0.0,
      MIN(
        100.0,
        (
          50.0 * (
            CAST(SUM(active_dwell_ms) AS REAL) /
            CASE
              WHEN SUM(active_dwell_ms + passive_dwell_ms) > 0
              THEN SUM(active_dwell_ms + passive_dwell_ms)
              ELSE 1
            END
          )
          + 25.0 * MIN(
            1.0,
            CAST(SUM(media_play_ms) AS REAL) /
            CASE
              WHEN SUM(active_dwell_ms) > 0 THEN SUM(active_dwell_ms)
              ELSE 1
            END
          )
          + 25.0 * (AVG(scroll_depth_pct) / 100.0)
          - MIN(30.0, (CAST(SUM(interruption_count) AS REAL) / COUNT(*)) * 10.0)
        )
      )
    ),
    2
  ) AS immersion_score
FROM attention_signals
GROUP BY category;
