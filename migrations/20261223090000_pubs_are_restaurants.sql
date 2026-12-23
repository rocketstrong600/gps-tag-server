-- A pub counts as a restaurant for Take-Out now. The places saved before were
-- looked up without them, so save them again.
DELETE FROM saved_places;
