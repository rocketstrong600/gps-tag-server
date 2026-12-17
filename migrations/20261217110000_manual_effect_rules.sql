-- Optional for existing timers and reminders. These fields follow curse identity visibility.
ALTER TABLE timed_effects ADD COLUMN instructions TEXT;
ALTER TABLE timed_effects ADD COLUMN consequence TEXT;
