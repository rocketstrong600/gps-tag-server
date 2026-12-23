-- The Curse Shop's odds are a list of steps now: what a spend is worth in
-- rarity and backfire risk, in either direction, straight between two steps
-- and level after the last. By default a dearer curse is the safer one.
ALTER TABLE game_sessions ADD COLUMN curse_steps_json TEXT NOT NULL
    DEFAULT '[{"spend":50,"rarity":20.0,"backfire":0.4},{"spend":100,"rarity":50.0,"backfire":0.25},{"spend":200,"rarity":80.0,"backfire":0.1},{"spend":350,"rarity":95.0,"backfire":0.05}]'
    CHECK (json_valid(curse_steps_json) AND json_type(curse_steps_json) = 'array');

-- A game that has started, or whose numbers were changed, keeps its odds: the
-- old curve read at five spends. A game still in setup on the old defaults
-- gets the new ones. SQLite is built without exp(), so e^x is its series,
-- which lands within half a percent of the old chance.
UPDATE game_sessions AS g SET curse_steps_json = (
    SELECT json_group_array(json_object(
        'spend', CAST(g.min_curse_cost + k * g.curse_spend_scale AS INTEGER),
        'rarity', round(100 - (100 - g.curse_rarity_floor) / (1+k*(1+k/2*(1+k/3*(1+k/4*(1+k/5*(1+k/6*(1+k/7))))))), 1),
        'backfire', round(g.curse_backfire_max - (g.curse_backfire_max - g.curse_backfire_base)
            / (1+r*(1+r/2*(1+r/3*(1+r/4*(1+r/5*(1+r/6*(1+r/7))))))), 3)))
    FROM (SELECT column1 AS k, column1 * g.curse_backfire_rate AS r
          FROM (VALUES (0.0), (0.5), (1.0), (2.0), (4.0))
          -- Half of a $1 scale isn't a step of its own.
          WHERE column1 <> 0.5 OR g.curse_spend_scale > 1 ORDER BY column1))
WHERE status <> 'setup' OR NOT (
    min_curse_cost = 50 AND curse_spend_scale = 100 AND curse_rarity_floor = 20
    AND curse_rarity_sigma = 22 AND curse_backfire_base = 0.08 AND curse_backfire_max = 0.70 AND curse_backfire_rate = 1);

ALTER TABLE game_sessions DROP COLUMN curse_backfire_max;
ALTER TABLE game_sessions DROP COLUMN curse_backfire_base;
ALTER TABLE game_sessions DROP COLUMN curse_backfire_rate;
ALTER TABLE game_sessions DROP COLUMN curse_rarity_floor;
ALTER TABLE game_sessions DROP COLUMN curse_spend_scale;
ALTER TABLE game_sessions DROP COLUMN min_curse_cost;
