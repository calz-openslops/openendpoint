-- User roles, account disabling and alert resolution notes.

-- Existing installations already have a role column; this adds the ability to
-- suspend an account without deleting its audit history.
ALTER TABLE users ADD COLUMN disabled INTEGER NOT NULL DEFAULT 0;

-- Resolution context written by the operator when closing an alert.
ALTER TABLE alerts ADD COLUMN resolution_note TEXT;
ALTER TABLE alerts ADD COLUMN resolved_by TEXT;
