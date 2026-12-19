CREATE TABLE project_progress_samples (
  owner_id   uuid   NOT NULL,
  project_id uuid   NOT NULL,
  day        date   NOT NULL,
  total      bigint NOT NULL CHECK (total BETWEEN 0 AND 9007199254740991),
  done       bigint NOT NULL CHECK (done BETWEEN 0 AND total),
  PRIMARY KEY (owner_id, project_id, day),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id) ON DELETE CASCADE
);

CREATE INDEX project_progress_samples_day_idx ON project_progress_samples (day);
