-- Earlier guest closing replies were internal notes. Only new closures may share the final reply.
ALTER TABLE support_requests
  ADD COLUMN reply_shared boolean NOT NULL DEFAULT false,
  ADD COLUMN assignee_id uuid REFERENCES users(id) ON DELETE SET NULL;

-- The opening message and final reply remain on support_requests for existing API clients.
CREATE TABLE support_messages (
  id uuid PRIMARY KEY DEFAULT uuid_v7(),
  request_id uuid NOT NULL REFERENCES support_requests(id) ON DELETE CASCADE,
  side text NOT NULL CHECK (side IN ('staff','requester')),
  body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 2000),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  attachment_name text,
  attachment_data bytea,
  CHECK ((attachment_name IS NULL) = (attachment_data IS NULL)),
  CHECK (octet_length(attachment_data) <= 1048616)
);
CREATE INDEX support_messages_request_idx ON support_messages(request_id, created_at, id);
