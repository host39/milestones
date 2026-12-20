ALTER TABLE labels ADD COLUMN label_links jsonb NOT NULL DEFAULT '[]'::jsonb
  CHECK (jsonb_typeof(label_links) = 'array' AND jsonb_array_length(label_links) <= 32);
