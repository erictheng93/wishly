CREATE INDEX support_requests_assignee_idx ON support_requests (assignee_id)
  WHERE assignee_id IS NOT NULL;

CREATE FUNCTION release_support_assignments() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE support_requests SET assignee_id = NULL WHERE assignee_id = NEW.id;
  RETURN NULL;
END $$;

CREATE TRIGGER users_release_support_assignments
  AFTER UPDATE ON users FOR EACH ROW
  WHEN (OLD.deleted_at IS NULL AND OLD.blocked_at IS NULL AND OLD.staff_roles && '{admin,support}'::text[]
    AND (NEW.deleted_at IS NOT NULL OR NEW.blocked_at IS NOT NULL OR NOT (NEW.staff_roles && '{admin,support}'::text[])))
  EXECUTE FUNCTION release_support_assignments();

UPDATE support_requests r SET assignee_id = NULL FROM users u
 WHERE r.assignee_id = u.id
   AND (u.deleted_at IS NOT NULL OR u.blocked_at IS NOT NULL OR NOT (u.staff_roles && '{admin,support}'::text[]));
