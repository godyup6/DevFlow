-- Preserve rowids because the listener uses them to order queued runs.
CREATE TABLE runs_v10 (
    id TEXT PRIMARY KEY,
    workflow TEXT NOT NULL REFERENCES workflows(id),
    node TEXT NOT NULL,
    plan TEXT NOT NULL,
    platform TEXT NOT NULL CHECK(length(platform) BETWEEN 1 AND 64 AND platform <> 'shared'
        AND platform GLOB '[a-z]*' AND platform NOT GLOB '*[^a-z0-9_-]*'),
    input TEXT NOT NULL CHECK(json_valid(input)),
    schedule TEXT REFERENCES run_schedules(id),
    status TEXT NOT NULL CHECK(status IN ('queued','claimed','review','failed','cancelled','stale','accepted','rejected')),
    agent TEXT,
    attempt TEXT UNIQUE,
    generation INTEGER NOT NULL DEFAULT 0,
    lease_until INTEGER,
    handoff TEXT CHECK(handoff IS NULL OR json_valid(handoff)),
    result TEXT CHECK(result IS NULL OR json_valid(result)),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    block_reason TEXT,
    progress TEXT CHECK(json_valid(progress) OR progress IS NULL),
    phase TEXT NOT NULL DEFAULT 'develop' CHECK(phase IN ('develop','verify','repair')),
    repairs INTEGER NOT NULL DEFAULT 0,
    auto_submit TEXT,
    CHECK((status='claimed') = (lease_until IS NOT NULL))
);
INSERT INTO runs_v10(rowid, id, workflow, node, plan, platform, input, schedule, status,
    agent, attempt, generation, lease_until, handoff, result, created_at, block_reason,
    progress, phase, repairs, auto_submit)
SELECT rowid, id, workflow, node, plan, platform, input, schedule, status,
    agent, attempt, generation, lease_until, handoff, result, created_at, block_reason,
    progress, phase, repairs, auto_submit FROM runs;
DROP TABLE runs;
ALTER TABLE runs_v10 RENAME TO runs;
