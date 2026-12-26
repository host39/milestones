-- Milestones baseline for a new PostgreSQL 18 database.
-- The RSAuth migrator installs auth.users before this migration runs.

-- An application row to lock while committing a write. RSAuth removes it on sign-out.
CREATE TABLE write_sessions (
  session_id uuid PRIMARY KEY REFERENCES auth.sessions (id) ON DELETE CASCADE
);

-- Reserve each UUIDv7 once for the lifetime of the installation, including tombstones.
-- Both live records and tombstones retain their RSAuth owner.
-- All three instants are signed Unix microseconds.
CREATE TABLE records (
  created_at    bigint NOT NULL,
  updated_at    bigint NOT NULL,
  deleted_at    bigint,
  revision      bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
  revision_base bigint NOT NULL DEFAULT 0,
  id            uuid    PRIMARY KEY,
  owner_id      uuid    NOT NULL CHECK (owner_id <> '00000000-0000-0000-0000-000000000000'),
  retired       boolean NOT NULL DEFAULT false,
  kind          text    NOT NULL CHECK (kind IN ('goal', 'project', 'project_view', 'project_field', 'task', 'subtask', 'attachment', 'label', 'label_assignment', 'dependency')),
  CHECK ((get_byte(uuid_send(id), 6) >> 4) = 7 AND (get_byte(uuid_send(id), 8) & 192) = 128),
  CONSTRAINT records_check CHECK (created_at <= updated_at),
  CONSTRAINT records_check1 CHECK (deleted_at IS NULL OR deleted_at = updated_at),
  CONSTRAINT records_check2 CHECK (revision_base >= 0 AND revision_base < revision),
  CONSTRAINT records_check3 CHECK (NOT retired OR deleted_at IS NOT NULL),
  UNIQUE (owner_id, id, kind),
  -- This immediate constraint returns the foreign key violation mapped by RSAuth.
  FOREIGN KEY (owner_id) REFERENCES auth.users (id) ON DELETE NO ACTION NOT DEFERRABLE
);

-- Imported deletion history has no work_items content. Retain only the
-- scoped activity path, with references to live or deleted identities.
CREATE TABLE deleted_work_scope (
  id           uuid PRIMARY KEY NOT NULL,
  owner_id     uuid NOT NULL,
  project_id   uuid NOT NULL,
  parent_id    uuid,
  kind         text NOT NULL CHECK (kind IN ('task', 'subtask')),
  project_kind text NOT NULL DEFAULT 'project' CHECK (project_kind = 'project'),
  parent_kind  text NOT NULL DEFAULT 'task' CHECK (parent_kind = 'task'),
  CHECK ((kind = 'task') = (parent_id IS NULL)),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, project_id, project_kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, parent_id, parent_kind) REFERENCES records (owner_id, id, kind)
);

CREATE TABLE goals (
  sort_order  bigint  NOT NULL DEFAULT 0 CHECK (sort_order BETWEEN 0 AND 4294967295),
  color       integer CHECK (color BETWEEN 0 AND 16777215),
  id          uuid    PRIMARY KEY,
  owner_id    uuid    NOT NULL,
  kind        text    NOT NULL DEFAULT 'goal' CHECK (kind = 'goal'),
  title       text    NOT NULL CHECK (char_length(title) BETWEEN 1 AND 160 AND btrim(title) <> ''),
  description text    NOT NULL DEFAULT '',
  icon        text    NOT NULL DEFAULT '',
  UNIQUE (owner_id, id),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind)
);

-- Retain field flags and the initiating actor without storing the user's content.
-- The source is set only for accepted Taskies changes.
CREATE TABLE record_activity (
  revision    bigint NOT NULL CHECK (revision > 0),
  occurred_at bigint NOT NULL,
  owner_id    uuid NOT NULL,
  record_id   uuid NOT NULL,
  user_id     uuid NOT NULL,
  title       boolean NOT NULL DEFAULT FALSE,
  description boolean NOT NULL DEFAULT FALSE,
  icon        boolean NOT NULL DEFAULT FALSE,
  color       boolean NOT NULL DEFAULT FALSE,
  sort_order  boolean NOT NULL DEFAULT FALSE,
  goal_link   boolean NOT NULL DEFAULT FALSE,
  readme      boolean NOT NULL DEFAULT FALSE,
  start_date  boolean NOT NULL DEFAULT FALSE,
  end_date    boolean NOT NULL DEFAULT FALSE,
  archived    boolean NOT NULL DEFAULT FALSE,
  status      boolean NOT NULL DEFAULT FALSE,
  progress    boolean NOT NULL DEFAULT FALSE,
  views       boolean NOT NULL DEFAULT FALSE,
  deleted     boolean NOT NULL DEFAULT FALSE,
  priority    boolean NOT NULL DEFAULT FALSE,
  estimate    boolean NOT NULL DEFAULT FALSE,
  tracked_minutes boolean NOT NULL DEFAULT FALSE,
  fields          boolean NOT NULL DEFAULT FALSE,
  custom_fields   boolean NOT NULL DEFAULT FALSE,
  links           boolean NOT NULL DEFAULT FALSE,
  assignees       boolean NOT NULL DEFAULT FALSE,
  project         boolean NOT NULL DEFAULT FALSE,
  kind        text NOT NULL CHECK (kind IN ('goal', 'project', 'task', 'subtask')),
  source      text,
  CONSTRAINT record_activity_check1 CHECK (title OR description OR icon OR color OR sort_order OR goal_link OR readme
         OR start_date OR end_date OR archived OR status OR progress OR views OR deleted
         OR priority OR estimate OR tracked_minutes OR fields OR custom_fields OR links OR assignees OR project),
  CONSTRAINT record_activity_check2 CHECK (NOT fields OR kind = 'project'),
  CONSTRAINT record_activity_check3 CHECK (NOT custom_fields OR kind = 'task'),
  CONSTRAINT record_activity_check4 CHECK (NOT (links OR assignees OR project) OR kind IN ('task', 'subtask')),
  CONSTRAINT record_activity_check5 CHECK (source IS NULL OR (source = 'taskies' AND kind IN ('project', 'task', 'subtask'))),
  PRIMARY KEY (owner_id, record_id, revision),
  FOREIGN KEY (owner_id, record_id, kind) REFERENCES records (owner_id, id, kind)
);

CREATE FUNCTION reject_activity_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'Activity is append-only';
END;
$$;

CREATE TRIGGER immutable_record_activity
BEFORE UPDATE OR TRUNCATE ON record_activity
FOR EACH STATEMENT EXECUTE FUNCTION reject_activity_change();

-- A reviewed account replacement may remove only the caller's activity.
CREATE FUNCTION protect_activity_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF current_setting('milestones.replace_owner', true) = OLD.owner_id::text THEN
    RETURN OLD;
  END IF;
  RAISE EXCEPTION 'Activity is append-only';
END;
$$;

CREATE TRIGGER protect_activity_delete
BEFORE DELETE ON record_activity
FOR EACH ROW EXECUTE FUNCTION protect_activity_delete();

CREATE TABLE projects (
  color             integer CHECK (color BETWEEN 0 AND 16777215),
  start_date        date    CHECK (start_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  end_date          date    CHECK (end_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  id                uuid    PRIMARY KEY,
  owner_id          uuid    NOT NULL,
  goal_id           uuid,
  archived          boolean NOT NULL DEFAULT false,
  kind              text    NOT NULL DEFAULT 'project' CHECK (kind = 'project'),
  title             text    NOT NULL CHECK (char_length(title) BETWEEN 1 AND 160 AND btrim(title) <> ''),
  short_description text    NOT NULL DEFAULT '',
  readme            text    NOT NULL DEFAULT '',
  icon              text    NOT NULL DEFAULT '',
  status            text    NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'in_progress', 'completed')),
  CHECK (start_date <= end_date),
  UNIQUE (owner_id, id),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, goal_id) REFERENCES goals (owner_id, id)
);

CREATE INDEX projects_goal_idx ON projects (owner_id, goal_id);

-- Who a goal or project is shared with. A member of a goal reaches all its projects.
CREATE TABLE members (
  created_at  timestamptz NOT NULL DEFAULT now(),
  accepted_at timestamptz,
  id          uuid NOT NULL UNIQUE DEFAULT uuidv7(),
  owner_id    uuid NOT NULL,
  record_id   uuid NOT NULL,
  account_id  uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  kind        text NOT NULL CHECK (kind IN ('goal', 'project')),
  role        text NOT NULL CHECK (role IN ('editor', 'viewer')),
  invited_as  text NOT NULL CHECK (char_length(invited_as) BETWEEN 1 AND 254),
  PRIMARY KEY (record_id, account_id),
  CHECK (owner_id <> account_id),
  FOREIGN KEY (owner_id, record_id, kind) REFERENCES records (owner_id, id, kind) ON DELETE CASCADE
);

CREATE INDEX members_account_idx ON members (account_id, record_id);

-- Every account that may open a project. Someone in both the project and its goal has two rows.
CREATE VIEW project_access AS
SELECT owner_id, id AS project_id, owner_id AS account_id, 'owner'::text AS role FROM projects
UNION ALL
SELECT p.owner_id, p.id, m.account_id, m.role FROM projects p
  JOIN members m ON m.owner_id = p.owner_id AND m.record_id IN (p.id, p.goal_id)
  WHERE m.accepted_at IS NOT NULL;

CREATE TABLE project_progress_samples (
  total      bigint NOT NULL CHECK (total BETWEEN 0 AND 9007199254740991),
  done       bigint NOT NULL CHECK (done BETWEEN 0 AND total),
  day        date   NOT NULL,
  owner_id   uuid   NOT NULL,
  project_id uuid   NOT NULL,
  PRIMARY KEY (owner_id, project_id, day),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id) ON DELETE CASCADE
);

CREATE INDEX project_progress_samples_day_idx ON project_progress_samples (day);

-- Keep this private preference with the stable identity, including through
-- replacement of a planning backup that contains the same project.
CREATE TABLE assistant_project_preferences (
  owner_id     uuid    NOT NULL,
  project_id   uuid    NOT NULL,
  excluded     boolean NOT NULL,
  project_kind text    NOT NULL DEFAULT 'project' CHECK (project_kind = 'project'),
  PRIMARY KEY (owner_id, project_id),
  FOREIGN KEY (owner_id, project_id, project_kind) REFERENCES records (owner_id, id, kind) ON DELETE CASCADE
);

CREATE TABLE project_fields (
  sort_order bigint NOT NULL CHECK (sort_order BETWEEN 0 AND 4294967295),
  auto_duration_days INTEGER,
  auto_break_days INTEGER,
  id         uuid PRIMARY KEY,
  owner_id   uuid NOT NULL,
  project_id uuid NOT NULL,
  kind       text NOT NULL DEFAULT 'project_field' CHECK (kind = 'project_field'),
  title      text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 160 AND btrim(title) <> ''),
  field_type text NOT NULL CHECK (field_type IN ('text', 'number', 'date', 'single_select', 'iteration')),
  unit       text CHECK (unit IS NULL OR field_type = 'number' AND char_length(unit) BETWEEN 1 AND 16 AND btrim(unit) <> ''),
  CHECK ((auto_duration_days IS NULL AND auto_break_days IS NULL)
        OR (field_type = 'iteration' AND auto_duration_days IS NOT NULL AND auto_break_days IS NOT NULL
            AND auto_duration_days BETWEEN 1 AND 366 AND auto_break_days BETWEEN 0 AND 365)),
  UNIQUE (owner_id, project_id, id),
  UNIQUE (owner_id, project_id, id, field_type),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id)
);

CREATE INDEX project_fields_order_idx ON project_fields (owner_id, project_id, sort_order, id);

CREATE INDEX scheduled_fields_idx ON project_fields (owner_id, project_id, id)
  WHERE auto_duration_days IS NOT NULL;

-- A retired option keeps its ID only while a deleted task still refers to it.
CREATE TABLE project_field_options (
  sort_order INTEGER CHECK (sort_order BETWEEN 0 AND 31),
  color INTEGER NOT NULL CHECK (color BETWEEN 0 AND 16777215),
  owner_id uuid NOT NULL,
  project_id uuid NOT NULL,
  field_id uuid NOT NULL,
  id uuid NOT NULL,
  field_type TEXT NOT NULL DEFAULT 'single_select' CHECK (field_type = 'single_select'),
  name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64 AND trim(name) <> ''),
  description TEXT NOT NULL CHECK (char_length(description) <= 256),
  PRIMARY KEY (owner_id, project_id, field_id, id),
  UNIQUE (owner_id, project_id, field_id, sort_order),
  FOREIGN KEY (owner_id, project_id, field_id, field_type)
    REFERENCES project_fields (owner_id, project_id, id, field_type)
);

-- Link each cycle to its predecessor's inclusive end, ruling out overlaps and missing cycles.
CREATE TABLE project_field_iterations (
  ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 1 AND 3652059),
  previous_ordinal INTEGER GENERATED ALWAYS AS (NULLIF(ordinal - 1, 0)) STORED,
  duration_days INTEGER NOT NULL CHECK (duration_days BETWEEN 1 AND 366),
  first_date date NOT NULL CHECK (first_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  last_date date NOT NULL CHECK (last_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  previous_end date,
  owner_id uuid NOT NULL,
  project_id uuid NOT NULL,
  field_id uuid NOT NULL,
  id uuid NOT NULL,
  field_type TEXT NOT NULL DEFAULT 'iteration' CHECK (field_type = 'iteration'),
  name text CHECK (char_length(name) BETWEEN 1 AND 64 AND name = trim(name)),
  CHECK (duration_days = last_date - first_date + 1),
  CHECK ((ordinal = 1) = (previous_end IS NULL)),
  CHECK (first_date > previous_end),
  PRIMARY KEY (owner_id, project_id, field_id, id),
  UNIQUE (owner_id, project_id, field_id, ordinal),
  UNIQUE (owner_id, project_id, field_id, ordinal, last_date),
  FOREIGN KEY (owner_id, project_id, field_id, field_type)
    REFERENCES project_fields (owner_id, project_id, id, field_type),
  FOREIGN KEY (owner_id, project_id, field_id, previous_ordinal, previous_end)
    REFERENCES project_field_iterations (owner_id, project_id, field_id, ordinal, last_date)
);

CREATE TABLE project_views (
  sort_order bigint NOT NULL CHECK (sort_order BETWEEN 0 AND 4294967295),
  id         uuid   PRIMARY KEY,
  owner_id   uuid   NOT NULL,
  project_id uuid   NOT NULL,
  board_column_field_id uuid,
  roadmap_start_field_id uuid,
  roadmap_end_field_id uuid,
  kind       text   NOT NULL DEFAULT 'project_view' CHECK (kind = 'project_view'),
  title      text   NOT NULL CHECK (char_length(title) BETWEEN 1 AND 160 AND btrim(title) <> ''),
  layout     text   NOT NULL CHECK (layout IN ('table', 'board', 'roadmap')),
  board_swimlane text NOT NULL DEFAULT 'none' CHECK (board_swimlane IN ('none', 'priority', 'assignee')),
  task_filter text NOT NULL DEFAULT '' CHECK (char_length(task_filter) <= 2048),
  sort_field text CHECK (sort_field IN ('title', 'status', 'priority', 'start', 'due')),
  sort_direction text CHECK (sort_direction IN ('asc', 'desc')),
  then_field text CHECK (then_field IN ('title', 'status', 'priority', 'start', 'due')),
  then_direction text CHECK (then_direction IN ('asc', 'desc')),
  table_grouping text NOT NULL DEFAULT 'none',
  table_column_widths jsonb NOT NULL DEFAULT '{}'::jsonb,
  table_columns text[] NOT NULL DEFAULT '{}',
  CONSTRAINT project_views_table_grouping
    CHECK (table_grouping IN ('none', 'status', 'priority', 'assignee') AND (table_grouping = 'none' OR layout = 'table')),
  CONSTRAINT project_views_table_column_widths
    CHECK (jsonb_typeof(table_column_widths) = 'object'
      AND (layout = 'table' OR table_column_widths = '{}'::jsonb)),
  CONSTRAINT project_views_table_columns
    CHECK (cardinality(table_columns) <= 104
      AND (cardinality(table_columns) = 0
        OR (layout = 'table' AND array_position(table_columns, 'title') IS NOT NULL))),
  CHECK (board_column_field_id IS NULL OR layout = 'board'),
  CHECK (board_swimlane = 'none' OR layout = 'board'),
  CHECK (layout = 'roadmap' OR (roadmap_start_field_id IS NULL AND roadmap_end_field_id IS NULL)),
  CHECK ((sort_field IS NULL) = (sort_direction IS NULL)),
  CHECK ((then_field IS NULL) = (then_direction IS NULL)),
  CHECK (then_field IS NULL OR (sort_field IS NOT NULL AND then_field <> sort_field)),
  UNIQUE (owner_id, project_id, id),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id),
  FOREIGN KEY (owner_id, project_id, board_column_field_id) REFERENCES project_fields (owner_id, project_id, id),
  FOREIGN KEY (owner_id, project_id, roadmap_start_field_id) REFERENCES project_fields (owner_id, project_id, id),
  FOREIGN KEY (owner_id, project_id, roadmap_end_field_id) REFERENCES project_fields (owner_id, project_id, id)
);

CREATE INDEX project_views_order_idx ON project_views (owner_id, project_id, sort_order, id);
CREATE INDEX project_views_board_field_idx ON project_views (owner_id, project_id, board_column_field_id)
  WHERE board_column_field_id IS NOT NULL;

CREATE TABLE view_visible_fields (
  owner_id uuid NOT NULL,
  project_id uuid NOT NULL,
  view_id uuid NOT NULL,
  field_id uuid NOT NULL,
  PRIMARY KEY (owner_id, project_id, view_id, field_id),
  FOREIGN KEY (owner_id, project_id, view_id) REFERENCES project_views (owner_id, project_id, id),
  FOREIGN KEY (owner_id, project_id, field_id) REFERENCES project_fields (owner_id, project_id, id)
);

CREATE INDEX view_visible_fields_field_idx ON view_visible_fields (owner_id, project_id, field_id);

CREATE TABLE board_wip_limits (
  max_items integer NOT NULL CHECK (max_items BETWEEN 0 AND 100000),
  owner_id uuid NOT NULL,
  project_id uuid NOT NULL,
  view_id uuid NOT NULL,
  lane_id uuid NOT NULL,
  lane_kind text NOT NULL CHECK (lane_kind IN ('todo','in_progress','done','single_select','iteration','unassigned')),
  CHECK ((lane_id <> '00000000-0000-0000-0000-000000000000') = (lane_kind IN ('single_select','iteration'))),
  PRIMARY KEY (owner_id, project_id, view_id, lane_kind, lane_id),
  FOREIGN KEY (owner_id, project_id, view_id) REFERENCES project_views (owner_id, project_id, id)
);

-- Only a task in this project can be a parent. A subtask can never be the parent of a row.
-- A task that moves to another project takes its subtasks and what hangs on them along.
CREATE TABLE work_items (
  estimate_points double precision CHECK (estimate_points BETWEEN 0 AND 100000),
  tracked_minutes bigint CHECK (tracked_minutes BETWEEN 0 AND 4294967295),
  sort_order      bigint NOT NULL DEFAULT 0 CHECK (sort_order BETWEEN 0 AND 4294967295),
  start_date      date   CHECK (start_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  due_date        date   CHECK (due_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  id              uuid   PRIMARY KEY,
  owner_id        uuid   NOT NULL,
  project_id      uuid   NOT NULL,
  parent_id       uuid,
  parent_kind     text   NOT NULL DEFAULT 'task' CHECK (parent_kind = 'task'),
  kind            text   NOT NULL CHECK (kind IN ('task', 'subtask')),
  title           text   NOT NULL CHECK (char_length(title) BETWEEN 1 AND 160 AND btrim(title) <> ''),
  title_key       text COLLATE "C" NOT NULL,
  description     text   NOT NULL DEFAULT '',
  status          text   NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'done')),
  priority        text   NOT NULL DEFAULT 'medium' CHECK (priority IN ('low', 'medium', 'high', 'urgent')),
  CHECK (start_date <= due_date),
  CHECK ((kind = 'task') = (parent_id IS NULL)),
  UNIQUE (owner_id, project_id, id, kind),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id),
  FOREIGN KEY (owner_id, project_id, parent_id, parent_kind)
    REFERENCES work_items (owner_id, project_id, id, kind) ON UPDATE CASCADE
);

CREATE INDEX work_items_parent_idx ON work_items (owner_id, project_id, parent_id);

CREATE TABLE work_links (
  taskies_sync_at bigint CHECK (taskies_sync_at IS NULL OR app = 'taskies'),
  position   integer NOT NULL CHECK (position BETWEEN 0 AND 31),
  owner_id   uuid    NOT NULL,
  project_id uuid    NOT NULL,
  work_id    uuid    NOT NULL,
  kind       text    NOT NULL CHECK (kind IN ('task', 'subtask')),
  app        text    NOT NULL CHECK (app IN ('taskies', 'habits', 'milestones')),
  server     text    NOT NULL CHECK (octet_length(server) BETWEEN 1 AND 2048),
  remote_id  text    NOT NULL CHECK (char_length(remote_id) BETWEEN 1 AND 200),
  PRIMARY KEY (owner_id, work_id, position),
  FOREIGN KEY (owner_id, project_id, work_id, kind)
    REFERENCES work_items (owner_id, project_id, id, kind) ON UPDATE CASCADE
);

CREATE TABLE task_comments (
  created_at bigint NOT NULL,
  id         uuid   PRIMARY KEY,
  owner_id   uuid   NOT NULL,
  project_id uuid   NOT NULL,
  task_id    uuid   NOT NULL,
  author_id  uuid   NOT NULL,
  task_kind  text   NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
  body       text   NOT NULL CHECK (char_length(body) BETWEEN 1 AND 2000),
  FOREIGN KEY (owner_id, project_id, task_id, task_kind)
    REFERENCES work_items (owner_id, project_id, id, kind) ON UPDATE CASCADE ON DELETE CASCADE
);

CREATE INDEX task_comments_thread_idx
    ON task_comments (owner_id, project_id, task_id, created_at DESC, id DESC);

-- An assignment counts only while the account is in project_access.
CREATE TABLE work_assignees (
  owner_id   uuid NOT NULL,
  project_id uuid NOT NULL,
  work_id    uuid NOT NULL,
  account_id uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  kind       text NOT NULL CHECK (kind IN ('task', 'subtask')),
  PRIMARY KEY (owner_id, work_id, account_id),
  FOREIGN KEY (owner_id, project_id, work_id, kind)
    REFERENCES work_items (owner_id, project_id, id, kind) ON UPDATE CASCADE ON DELETE CASCADE
);

CREATE INDEX work_assignees_account_idx ON work_assignees (account_id, project_id);

-- Without a row the account is told about everything.
CREATE TABLE notification_settings (
  account_id uuid    PRIMARY KEY REFERENCES auth.users (id) ON DELETE CASCADE,
  assigned   boolean NOT NULL,
  mentioned  boolean NOT NULL,
  commented  boolean NOT NULL
);

CREATE TABLE muted_projects (
  account_id uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  project_id uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  PRIMARY KEY (account_id, project_id)
);

-- Shown only while the account is in project_access.
CREATE TABLE notifications (
  created_at bigint  NOT NULL,
  id         uuid    PRIMARY KEY DEFAULT uuidv7(),
  account_id uuid    NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  actor_id   uuid    NOT NULL,
  owner_id   uuid    NOT NULL,
  project_id uuid    NOT NULL,
  work_id    uuid    NOT NULL REFERENCES work_items (id) ON DELETE CASCADE,
  is_read    boolean NOT NULL DEFAULT false,
  kind       text    NOT NULL CHECK (kind IN ('assigned', 'mentioned', 'commented')),
  CHECK (account_id <> actor_id)
);

CREATE INDEX notifications_page_idx ON notifications (account_id, created_at DESC, id DESC);
CREATE INDEX notifications_expiry_idx ON notifications (created_at);

CREATE TABLE status_updates (
  created_at  bigint NOT NULL,
  edited_at   bigint,
  start_date  date   CHECK (start_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  target_date date   CHECK (target_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  id          uuid   PRIMARY KEY,
  owner_id    uuid   NOT NULL,
  record_id   uuid   NOT NULL,
  author_id   uuid   NOT NULL,
  kind        text   NOT NULL CHECK (kind IN ('goal', 'project')),
  state       text   NOT NULL CHECK (state IN ('on_track', 'at_risk', 'off_track', 'complete')),
  note        text   NOT NULL CHECK (char_length(note) <= 2000),
  CHECK (start_date <= target_date),
  FOREIGN KEY (owner_id, record_id, kind) REFERENCES records (owner_id, id, kind) ON DELETE CASCADE
);

CREATE INDEX status_updates_page_idx ON status_updates (record_id, created_at DESC, id DESC);

CREATE TABLE taskies_recurrence (
  version   bigint NOT NULL CHECK (version BETWEEN 1 AND 4294967295),
  owner_id  uuid   NOT NULL,
  work_id   uuid   NOT NULL,
  kind      text   NOT NULL CHECK (kind IN ('task', 'subtask')),
  server    text   NOT NULL CHECK (octet_length(server) BETWEEN 1 AND 2048),
  remote_id text   NOT NULL CHECK (char_length(remote_id) BETWEEN 1 AND 200),
  summary   jsonb  NOT NULL,
  PRIMARY KEY (owner_id, work_id, server, remote_id),
  FOREIGN KEY (owner_id, work_id, kind) REFERENCES records(owner_id, id, kind) ON DELETE CASCADE
);

-- Existing installations can grant readonly SELECT on newly created tables.

CREATE TABLE taskies_time (
  task_created_at bigint NOT NULL CHECK (task_created_at BETWEEN 0 AND 253402300799999),
  generation      bigint NOT NULL CHECK (generation BETWEEN 1 AND 9007199254740991),
  owner_id        uuid   NOT NULL,
  work_id         uuid   NOT NULL,
  source_owner    uuid   NOT NULL,
  kind            text   NOT NULL CHECK (kind IN ('task', 'subtask')),
  server          text   NOT NULL CHECK (octet_length(server) BETWEEN 1 AND 2048),
  remote_id       text   NOT NULL CHECK (char_length(remote_id) BETWEEN 1 AND 200),
  entries         jsonb  NOT NULL CHECK (jsonb_typeof(entries) = 'array' AND jsonb_array_length(entries) <= 250),
  PRIMARY KEY (owner_id, work_id, server, remote_id),
  FOREIGN KEY (owner_id, work_id, kind) REFERENCES records(owner_id, id, kind) ON DELETE CASCADE
);

CREATE FUNCTION clear_deleted_taskies_time() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM taskies_time WHERE owner_id = NEW.owner_id AND work_id = NEW.id;
  RETURN NEW;
END $$;

CREATE TRIGGER clear_deleted_taskies_time
AFTER UPDATE OF deleted_at ON records FOR EACH ROW
WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL AND NEW.kind IN ('task', 'subtask'))
EXECUTE FUNCTION clear_deleted_taskies_time();

CREATE TABLE task_field_values (
  number_value double precision CHECK (number_value > '-Infinity' AND number_value < 'Infinity'),
  date_value   date CHECK (date_value BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'),
  owner_id     uuid NOT NULL,
  project_id   uuid NOT NULL,
  task_id      uuid NOT NULL,
  field_id     uuid NOT NULL,
  option_id    uuid,
  iteration_id uuid,
  task_kind    text NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
  field_type   text NOT NULL,
  text_value   text CHECK (char_length(text_value) <= 4096),
  CHECK ((field_type = 'single_select') = (option_id IS NOT NULL)),
  CHECK ((field_type = 'iteration') = (iteration_id IS NOT NULL)),
  CHECK ((field_type = 'text') = (text_value IS NOT NULL)),
  CHECK ((field_type = 'number') = (number_value IS NOT NULL)),
  CHECK ((field_type = 'date') = (date_value IS NOT NULL)),
  FOREIGN KEY (owner_id, project_id, field_id, option_id)
    REFERENCES project_field_options (owner_id, project_id, field_id, id),
  FOREIGN KEY (owner_id, project_id, field_id, iteration_id)
    REFERENCES project_field_iterations (owner_id, project_id, field_id, id),
  PRIMARY KEY (owner_id, project_id, task_id, field_id),
  FOREIGN KEY (owner_id, project_id, task_id, task_kind)
    REFERENCES work_items (owner_id, project_id, id, kind),
  FOREIGN KEY (owner_id, project_id, field_id, field_type)
    REFERENCES project_fields (owner_id, project_id, id, field_type)
);

CREATE INDEX task_field_values_field_idx ON task_field_values (owner_id, project_id, field_id, option_id);

CREATE TABLE view_task_order (
  rank       bigint NOT NULL,
  owner_id   uuid   NOT NULL,
  project_id uuid   NOT NULL,
  view_id    uuid   NOT NULL,
  task_id    uuid   NOT NULL,
  task_kind  text   NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
  PRIMARY KEY (owner_id, project_id, view_id, task_id),
  FOREIGN KEY (owner_id, project_id, view_id) REFERENCES project_views (owner_id, project_id, id),
  FOREIGN KEY (owner_id, project_id, task_id, task_kind)
    REFERENCES work_items (owner_id, project_id, id, kind)
);

CREATE INDEX view_task_order_task_idx ON view_task_order (owner_id, project_id, task_id);

-- File references use typed owner/goal or owner/project keys. File contents live outside this table.
-- Bind the local file store to this installation, including across database restores.
CREATE TABLE attachment_storage (
  id        uuid NOT NULL,
  root_id   uuid,
  singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton)
);
INSERT INTO attachment_storage (id) VALUES (uuidv7());

CREATE TABLE attachments (
  byte_size  bigint NOT NULL CHECK (byte_size >= 0),
  file_id    uuid   NOT NULL UNIQUE CHECK (
    (get_byte(uuid_send(file_id), 6) >> 4) = 7 AND (get_byte(uuid_send(file_id), 8) & 192) = 128
  ),
  id         uuid   PRIMARY KEY,
  owner_id   uuid   NOT NULL,
  goal_id    uuid,
  project_id uuid,
  work_id    uuid,
  kind       text   NOT NULL DEFAULT 'attachment' CHECK (kind = 'attachment'),
  work_kind  text   CHECK (work_kind IN ('task', 'subtask')),
  file_name  text   NOT NULL CHECK (
    btrim(file_name) NOT IN ('', '.', '..')
    AND position('/' IN file_name) = 0 AND position(chr(92) IN file_name) = 0
    AND position(':' IN file_name) = 0
  ),
  media_type text   NOT NULL CHECK (btrim(media_type) <> ''),
  CHECK (
    (goal_id IS NOT NULL AND project_id IS NULL AND work_id IS NULL AND work_kind IS NULL)
    OR (goal_id IS NULL AND project_id IS NOT NULL AND work_id IS NOT NULL AND work_kind IS NOT NULL)
  ),
  FOREIGN KEY (owner_id, goal_id) REFERENCES goals (owner_id, id),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, project_id, work_id, work_kind)
    REFERENCES work_items (owner_id, project_id, id, kind) ON UPDATE CASCADE
);

CREATE INDEX attachments_goal_idx ON attachments (owner_id, goal_id, id) WHERE goal_id IS NOT NULL;
CREATE INDEX attachments_work_idx ON attachments (owner_id, project_id, work_id, id) WHERE work_id IS NOT NULL;

-- The storage root is exclusively locked by its writer. On restart it reclaims
-- abandoned reservations before admitting any new requests.
CREATE TABLE attachment_uploads (
  byte_size  bigint NOT NULL CHECK (byte_size >= 0),
  file_id    uuid   PRIMARY KEY,
  owner_id   uuid   NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  purpose    text   NOT NULL CHECK (purpose IN ('attachment', 'sealed', 'plain'))
);

CREATE INDEX attachment_uploads_owner_idx ON attachment_uploads (owner_id, purpose);

-- A replacement queues only the caller's former physical files. Absence of
-- attachment metadata alone never permits removal of a published file.
CREATE TABLE retired_attachments (
  file_id uuid PRIMARY KEY,
  owner_id uuid NOT NULL
);

CREATE TABLE labels (
  color       integer NOT NULL CHECK (color BETWEEN 0 AND 16777215),
  id          uuid    PRIMARY KEY,
  owner_id    uuid    NOT NULL,
  project_id  uuid,
  kind        text    NOT NULL DEFAULT 'label' CHECK (kind = 'label'),
  name        text    NOT NULL CHECK (btrim(name) <> ''),
  description text    NOT NULL DEFAULT '',
  label_links jsonb   NOT NULL DEFAULT '[]'::jsonb
    CHECK (jsonb_typeof(label_links) = 'array' AND jsonb_array_length(label_links) <= 32),
  UNIQUE (owner_id, id),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id)
);

CREATE INDEX labels_project_idx ON labels (owner_id, project_id, id);

CREATE TABLE label_assignments (
  id         uuid    PRIMARY KEY,
  owner_id   uuid    NOT NULL,
  project_id uuid    NOT NULL,
  work_id    uuid    NOT NULL,
  label_id   uuid    NOT NULL,
  active     boolean NOT NULL DEFAULT true,
  kind       text    NOT NULL DEFAULT 'label_assignment' CHECK (kind = 'label_assignment'),
  work_kind  text    NOT NULL CHECK (work_kind IN ('task', 'subtask')),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, label_id) REFERENCES labels (owner_id, id),
  FOREIGN KEY (owner_id, project_id, work_id, work_kind)
    REFERENCES work_items (owner_id, project_id, id, kind) ON UPDATE CASCADE
);

CREATE UNIQUE INDEX label_assignments_live_idx ON label_assignments (owner_id, work_id, label_id) WHERE active;
CREATE INDEX label_assignments_work_idx ON label_assignments (owner_id, project_id, work_id, id) WHERE active;
CREATE INDEX label_assignments_label_idx ON label_assignments (owner_id, label_id, id) WHERE active;

-- A partial index cannot reference records.deleted_at directly. Retiring the
-- assignment record releases its pair atomically, including on bulk deletion.
CREATE FUNCTION deactivate_label_assignment() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE label_assignments SET active = false WHERE id = NEW.id;
  RETURN NEW;
END;
$$;

CREATE TRIGGER deactivate_label_assignment
AFTER UPDATE OF deleted_at ON records
FOR EACH ROW WHEN (NEW.kind = 'label_assignment' AND OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL)
EXECUTE FUNCTION deactivate_label_assignment();

CREATE TABLE dependencies (
  id           uuid    PRIMARY KEY,
  owner_id     uuid    NOT NULL,
  blocker_id   uuid    NOT NULL,
  blocked_id   uuid    NOT NULL,
  active       boolean NOT NULL DEFAULT true,
  kind         text    NOT NULL DEFAULT 'dependency' CHECK (kind = 'dependency'),
  blocker_kind text    NOT NULL CHECK (blocker_kind IN ('project', 'task', 'subtask')),
  blocked_kind text    NOT NULL CHECK (blocked_kind IN ('project', 'task', 'subtask')),
  CHECK (blocker_id <> blocked_id),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, blocker_id, blocker_kind) REFERENCES records (owner_id, id, kind),
  FOREIGN KEY (owner_id, blocked_id, blocked_kind) REFERENCES records (owner_id, id, kind)
);

CREATE UNIQUE INDEX dependencies_live_idx ON dependencies (owner_id, blocker_id, blocked_id) WHERE active;
CREATE INDEX dependencies_blocked_idx ON dependencies (owner_id, blocked_id) WHERE active;

CREATE FUNCTION deactivate_dependency() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE dependencies SET active = false WHERE owner_id = NEW.owner_id AND id = NEW.id;
  RETURN NEW;
END;
$$;

CREATE TRIGGER deactivate_dependency
AFTER UPDATE OF deleted_at ON records
FOR EACH ROW WHEN (NEW.kind = 'dependency' AND OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL)
EXECUTE FUNCTION deactivate_dependency();

-- One row per field. Label names stay on their own records so assignments need no reindex.
CREATE TABLE search_documents (
  weight   integer NOT NULL,
  owner_id uuid    NOT NULL,
  id       uuid    NOT NULL,
  kind     text    NOT NULL,
  terms    text    NOT NULL,
  words    tsvector GENERATED ALWAYS AS (array_to_tsvector(string_to_array(terms, ' '))) STORED,
  PRIMARY KEY (owner_id, id, weight),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
  CHECK ((kind IN ('goal', 'project', 'task') AND weight IN (1, 3))
         OR (kind = 'label' AND weight = 2))
);

CREATE INDEX search_documents_words_idx ON search_documents USING gin (words);

-- Include descendant tombstones from a bulk project deletion.
CREATE FUNCTION forget_document() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM search_documents WHERE owner_id = NEW.owner_id AND id = NEW.id;
  RETURN NEW;
END;
$$;

CREATE TRIGGER forget_document
AFTER UPDATE OF deleted_at ON records
FOR EACH ROW WHEN (NEW.kind IN ('goal', 'project', 'task', 'label') AND OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL)
EXECUTE FUNCTION forget_document();

CREATE TABLE owner_changes (
  revision bigint NOT NULL CHECK (revision > 0),
  owner_id uuid   PRIMARY KEY REFERENCES auth.users (id) ON DELETE CASCADE
);

-- The latest committed position of each record, including tombstones.
-- Coalesce revisions here and read metadata from records in the same statement.
CREATE TABLE record_changes (
  seq      bigint NOT NULL CHECK (seq > 0),
  owner_id uuid   NOT NULL,
  id       uuid   NOT NULL,
  kind     text   NOT NULL,
  PRIMARY KEY (owner_id, id, kind),
  UNIQUE (owner_id, seq),
  FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind)
);

-- Acquire the owner lock after all hierarchy locks, including bulk tombstones.
-- Concurrent commits serialize here. Bigint overflow aborts the whole commit.
CREATE FUNCTION advance_owner_cursor() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  position_id bigint;
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.revision = NEW.revision THEN
    RETURN NULL;
  END IF;
  INSERT INTO owner_changes (owner_id, revision) VALUES (NEW.owner_id, 1)
  ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1
  RETURNING revision INTO position_id;
  INSERT INTO record_changes (owner_id, id, kind, seq)
  VALUES (NEW.owner_id, NEW.id, NEW.kind, position_id)
  ON CONFLICT (owner_id, id, kind) DO UPDATE SET seq = EXCLUDED.seq;
  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER advance_owner_cursor
AFTER INSERT OR UPDATE ON records
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION advance_owner_cursor();

-- A due row stays due while its session lock is held. A crash therefore needs
-- no lease expiry or schedule reset before another worker can reclaim it.
CREATE TABLE scheduled_jobs (
  next_run_at     timestamptz NOT NULL DEFAULT now(),
  last_started_at timestamptz,
  last_finished_at timestamptz,
  generation      bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
  cadence_seconds integer NOT NULL CHECK (cadence_seconds > 0),
  failures        integer NOT NULL DEFAULT 0 CHECK (failures >= 0),
  name            text PRIMARY KEY,
  last_error      text CHECK (last_error IN ('handler_failed', 'timed_out')),
  CHECK ((failures = 0) = (last_error IS NULL))
);

-- Audit actors survive account removal. Only the initiating authenticated user ID,
-- event, outcome, observation time and transport peer are retained.
CREATE TABLE security_audit (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  occurred_at  timestamptz NOT NULL DEFAULT clock_timestamp(),
  actor_id     uuid NOT NULL,
  peer_address inet,
  event_type   text NOT NULL,
  outcome      text NOT NULL,
  CHECK ((event_type = 'backup.export.requested' AND outcome = 'accepted')
      OR (event_type = 'backup.export' AND outcome IN ('succeeded','failed'))
      OR (event_type = 'backup.restore' AND outcome IN ('succeeded','failed')))
);
CREATE INDEX security_audit_page ON security_audit (occurred_at, id);
CREATE INDEX security_audit_filter ON security_audit (event_type, occurred_at, id);

-- Only the retention worker sets the transaction-local expiration policy.
CREATE FUNCTION protect_security_audit() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  days integer;
BEGIN
  IF TG_OP = 'DELETE' THEN
    days := NULLIF(current_setting('milestones.audit_retention_days', true), '')::integer;
    IF days BETWEEN 1 AND 3650 AND OLD.occurred_at < now() - days * interval '24 hours' THEN
      RETURN OLD;
    END IF;
  END IF;
  RAISE EXCEPTION 'Security audit is append-only';
END;
$$;
CREATE TRIGGER security_audit_immutable BEFORE UPDATE OR TRUNCATE ON security_audit
FOR EACH STATEMENT EXECUTE FUNCTION protect_security_audit();
CREATE TRIGGER security_audit_expiry BEFORE DELETE ON security_audit
FOR EACH ROW EXECUTE FUNCTION protect_security_audit();

-- A ready archive remains available while its successor is built.
CREATE TABLE backup_exports (
  requested_at timestamptz NOT NULL DEFAULT now(),
  next_attempt timestamptz NOT NULL DEFAULT now(),
  size_bytes   bigint CHECK (size_bytes BETWEEN 1 AND 1073741824),
  request_event bigint REFERENCES security_audit (id) ON DELETE SET NULL,
  attempts     integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  owner_id     uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  id           uuid PRIMARY KEY,
  artifact     uuid UNIQUE,
  include_attachments boolean NOT NULL,
  project_ids  uuid[] CHECK (cardinality(project_ids) BETWEEN 1 AND 100),
  state        text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','running','ready','failed')),
  failure_reason text CHECK (failure_reason IN ('files', 'records', 'metadata', 'archive', 'restore')),
  CHECK (failure_reason IS NULL OR state = 'failed'),
  CHECK ((state = 'ready') = (size_bytes IS NOT NULL)),
  CHECK ((state IN ('running','ready')) = (artifact IS NOT NULL))
);
CREATE INDEX backup_request_event ON backup_exports (request_event);
-- A new export replaces only an archive with the same project selection.
CREATE UNIQUE INDEX backup_ready ON backup_exports (owner_id, project_ids) NULLS NOT DISTINCT WHERE state = 'ready';
CREATE UNIQUE INDEX backup_pending ON backup_exports (owner_id) WHERE state <> 'ready';

-- Record positive cleanup intent in the same commit as replacement or account removal.
CREATE TABLE retired_archives (
  retired_at    timestamptz NOT NULL DEFAULT now(),
  next_attempt  timestamptz NOT NULL DEFAULT now(),
  retry_seconds integer NOT NULL DEFAULT 60 CHECK (retry_seconds BETWEEN 60 AND 3600),
  artifact      uuid PRIMARY KEY
);
CREATE INDEX retired_archives_due ON retired_archives (next_attempt, artifact);
CREATE FUNCTION retire_archive() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.artifact IS NOT NULL AND (TG_OP = 'DELETE' OR OLD.artifact IS DISTINCT FROM NEW.artifact) THEN
    INSERT INTO retired_archives (artifact) VALUES (OLD.artifact);
  END IF;
  RETURN NULL;
END;
$$;
CREATE TRIGGER retire_archive AFTER DELETE OR UPDATE ON backup_exports
FOR EACH ROW EXECUTE FUNCTION retire_archive();

-- Standalone settings are never part of a planning snapshot or its change feed.
CREATE TABLE ai_providers (
  owner_id   uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  provider   text NOT NULL CHECK (provider IN ('openai', 'anthropic', 'openai-compatible')),
  model      text NOT NULL CHECK (octet_length(model) BETWEEN 1 AND 128),
  base_url   text CHECK (octet_length(base_url) BETWEEN 1 AND 512),
  sealed_key bytea CHECK (octet_length(sealed_key) BETWEEN 42 AND 2089),
  PRIMARY KEY (owner_id, provider),
  CHECK ((provider = 'openai-compatible') = (base_url IS NOT NULL))
);

CREATE TABLE assistant_replies (
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  owner_id   uuid        NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  id         uuid        NOT NULL,
  prompt     text        NOT NULL CHECK (octet_length(prompt) BETWEEN 1 AND 4096),
  reply      text        NOT NULL CHECK (octet_length(reply) BETWEEN 1 AND 16000),
  PRIMARY KEY (owner_id, id)
);

CREATE INDEX assistant_replies_recent ON assistant_replies (owner_id, created_at DESC, id DESC);

-- Account settings, outside planning snapshots and the change feed. Without a row MCP is off.
-- NULL project_ids selects every project. A listed project may be deleted later.
CREATE TABLE mcp_settings (
  owner_id          uuid    PRIMARY KEY REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  enabled           boolean NOT NULL,
  allow_destructive boolean NOT NULL,
  project_ids       uuid[]  CHECK (cardinality(project_ids) BETWEEN 1 AND 100)
);

-- The token and record may be gone when the owner reads this. RSAuth seals the earlier record
-- content in undo to this account and action.
CREATE TABLE mcp_actions (
  occurred_at timestamptz NOT NULL,
  undone_at   timestamptz,
  id          uuid        PRIMARY KEY,
  owner_id    uuid        NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  token_id    uuid        NOT NULL,
  record_id   uuid,
  tool        text        NOT NULL CHECK (octet_length(tool) BETWEEN 1 AND 64),
  outcome     text        NOT NULL CHECK (outcome IN ('started', 'succeeded', 'failed')),
  undo        bytea       CHECK (undo IS NULL OR outcome = 'succeeded')
);

CREATE INDEX mcp_actions_page ON mcp_actions (owner_id, id DESC);
CREATE INDEX mcp_actions_expiry ON mcp_actions (occurred_at);

CREATE TABLE mcp_connections (
  expires_at        timestamptz NOT NULL,
  token_id          uuid        PRIMARY KEY,
  owner_id          uuid        NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  disconnected      boolean     NOT NULL DEFAULT false,
  allow_destructive boolean     NOT NULL,
  project_ids       uuid[]      CHECK (cardinality(project_ids) BETWEEN 1 AND 100)
);

CREATE INDEX mcp_connections_owner ON mcp_connections (owner_id);

-- Each account owns exactly one vault. Starting over removes the account's encrypted spaces.
CREATE TABLE sealed_accounts (
  created_at timestamptz NOT NULL DEFAULT now(),
  next_upkeep_at timestamptz NOT NULL DEFAULT now(),
  owner_id   uuid PRIMARY KEY REFERENCES auth.vaults (user_id) ON DELETE CASCADE
);

CREATE INDEX sealed_accounts_upkeep_idx ON sealed_accounts (next_upkeep_at, owner_id);

-- What one key opens. The space of the account itself has the ID of the account, the others have
-- the ID of the RSAuth group that keeps their key.
-- A restore starts a new history at the position of the backup, because its sequence can overtake a
-- device that was disconnected.
CREATE TABLE sealed_spaces (
  seq              bigint NOT NULL DEFAULT 0 CHECK (seq >= 0),
  restore_seq      bigint NOT NULL DEFAULT 0 CHECK (restore_seq >= 0 AND restore_seq <= seq),
  id               uuid   PRIMARY KEY,
  owner_id         uuid   NOT NULL REFERENCES sealed_accounts (owner_id) ON DELETE CASCADE,
  record_id        uuid,
  goal_id          uuid,
  history          uuid   NOT NULL DEFAULT gen_random_uuid(),
  previous_history uuid,
  kind             text   NOT NULL CHECK (kind IN ('account', 'goal', 'project')),
  CONSTRAINT sealed_spaces_owner_record_key UNIQUE (owner_id, record_id),
  CHECK ((kind = 'account') = (id = owner_id)),
  CHECK ((kind = 'account') = (record_id IS NULL)),
  CHECK (goal_id IS NULL OR kind = 'project')
);

CREATE INDEX sealed_spaces_owner_idx ON sealed_spaces (owner_id);

-- Vault deletion cascades through application spaces. Queue owned RSAuth groups for removal by
-- the application. The IDs are enough, even after the owning account has started over.
CREATE TABLE retired_groups (id uuid PRIMARY KEY);

CREATE FUNCTION retire_group() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO retired_groups (id) VALUES (OLD.id) ON CONFLICT DO NOTHING;
  RETURN OLD;
END;
$$;

CREATE TRIGGER retire_group AFTER DELETE ON sealed_spaces
FOR EACH ROW WHEN (OLD.kind <> 'account') EXECUTE FUNCTION retire_group();

CREATE TABLE vault_cleanup (
  id boolean PRIMARY KEY CHECK (id),
  observed_at bigint NOT NULL
);

CREATE TABLE sealed_members (
  created_at  timestamptz NOT NULL DEFAULT now(),
  accepted_at timestamptz,
  space_id    uuid NOT NULL REFERENCES sealed_spaces (id) ON DELETE CASCADE,
  account_id  uuid NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  role        text NOT NULL CHECK (role IN ('editor', 'viewer')),
  invited_as  text NOT NULL CHECK (char_length(invited_as) BETWEEN 1 AND 254),
  title_kid    text CHECK (octet_length(title_kid) = 22),
  sealed_title text CHECK (octet_length(sealed_title) BETWEEN 1 AND 960),
  PRIMARY KEY (space_id, account_id),
  -- Only a pending invitation has the title of what it offers.
  CHECK ((title_kid IS NULL) = (sealed_title IS NULL)),
  CHECK (accepted_at IS NULL OR title_kid IS NULL)
);

CREATE INDEX sealed_members_account_idx ON sealed_members (account_id);

-- Every account that may open a space. Someone in both a project and its goal has two rows.
CREATE VIEW sealed_access AS
SELECT id AS space_id, owner_id, owner_id AS account_id, 'owner'::text AS role FROM sealed_spaces
UNION ALL
SELECT s.id, s.owner_id, m.account_id, m.role FROM sealed_spaces s
  JOIN sealed_spaces t ON t.id = s.id OR (t.owner_id = s.owner_id AND t.record_id = s.goal_id)
  JOIN sealed_members m ON m.space_id = t.id
  WHERE m.accepted_at IS NOT NULL;

-- Files are encrypted on the device. Unreferenced files are removed after a day, or at start over.
CREATE TABLE sealed_files (
  created_at timestamptz NOT NULL DEFAULT now(),
  byte_size  bigint  NOT NULL CHECK (byte_size >= 0),
  id         uuid    PRIMARY KEY,
  owner_id   uuid    NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE
);

CREATE INDEX sealed_files_owner_idx ON sealed_files (owner_id);

CREATE FUNCTION retire_sealed_file() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO retired_attachments (file_id, owner_id) VALUES (OLD.id, OLD.owner_id)
    ON CONFLICT DO NOTHING;
  RETURN OLD;
END;
$$;

CREATE TRIGGER retire_sealed_file AFTER DELETE ON sealed_files
FOR EACH ROW EXECUTE FUNCTION retire_sealed_file();

-- Ciphertext. A record that was removed from the space keeps a sealed proof of the removal.
CREATE TABLE sealed_records (
  feed_position bigint GENERATED BY DEFAULT AS IDENTITY UNIQUE,
  version  bigint NOT NULL CHECK (version > 0),
  seq      bigint NOT NULL CHECK (seq > 0),
  space_id uuid   NOT NULL REFERENCES sealed_spaces (id) ON DELETE CASCADE,
  id       uuid   NOT NULL,
  file_id  uuid   REFERENCES sealed_files (id),
  removed  boolean NOT NULL DEFAULT false,
  kind     text   NOT NULL CHECK (kind IN ('goal', 'project', 'progress', 'work', 'work_links', 'field', 'view', 'label',
    'label_assignment', 'dependency', 'attachment', 'comment', 'status_update', 'activity', 'chat', 'inbox')),
  kid      text   NOT NULL CHECK (char_length(kid) = 22),
  sealed   text   NOT NULL CHECK (sealed ~ '^[A-Za-z0-9_-]+$'),
  PRIMARY KEY (space_id, kind, id),
  UNIQUE (space_id, seq),
  CHECK (file_id IS NULL OR (kind = 'attachment' AND NOT removed))
);

CREATE INDEX sealed_records_file_idx ON sealed_records (file_id) WHERE file_id IS NOT NULL;

-- A request that passed the check before the account was encrypted must not leave plaintext.
CREATE FUNCTION refuse_plaintext() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT FROM sealed_accounts WHERE owner_id = NEW.owner_id) THEN
    RAISE EXCEPTION 'The account is encrypted';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER refuse_plaintext BEFORE INSERT ON records
FOR EACH ROW EXECUTE FUNCTION refuse_plaintext();
CREATE TRIGGER refuse_plaintext BEFORE INSERT ON assistant_replies
FOR EACH ROW EXECUTE FUNCTION refuse_plaintext();
CREATE TRIGGER refuse_plaintext BEFORE INSERT ON backup_exports
FOR EACH ROW EXECUTE FUNCTION refuse_plaintext();

-- An ID stays with its account when encryption is turned on or off.
CREATE TABLE record_reservations (
  id       uuid NOT NULL CONSTRAINT record_reservations_id UNIQUE,
  owner_id uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  kind     text NOT NULL,
  PRIMARY KEY (id, owner_id, kind)
);

CREATE INDEX record_reservations_owner ON record_reservations (owner_id);

-- A sealed envelope does not reveal whether work is a task or subtask. Private app links use the ID
-- of their task.
CREATE FUNCTION reservation_kind(text) RETURNS text LANGUAGE sql IMMUTABLE STRICT AS $$
  SELECT CASE $1
    WHEN 'task'          THEN 'work'
    WHEN 'subtask'       THEN 'work'
    WHEN 'project_field' THEN 'field'
    WHEN 'project_view'  THEN 'view'
    WHEN 'progress'      THEN NULL
    WHEN 'work_links'    THEN NULL
    WHEN 'comment'       THEN NULL
    WHEN 'status_update' THEN NULL
    WHEN 'activity'      THEN NULL
    WHEN 'chat'          THEN NULL
    WHEN 'inbox'         THEN NULL
    ELSE $1 END
$$;

CREATE FUNCTION reserve_record_id() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  claimant uuid;
  matches boolean;
  encrypted boolean := TG_TABLE_NAME = 'sealed_records';
BEGIN
  IF encrypted THEN
    -- The space's owner holds the reservation, even when an editor writes.
    SELECT owner_id INTO STRICT claimant FROM sealed_spaces WHERE id = NEW.space_id;
  ELSE
    claimant := NEW.owner_id;
  END IF;

  -- An initial insert races on the unique index. Same-owner encrypted moves
  -- can race too. Only an explicit replacement or decryption may restore a
  -- retired reservation to plaintext.
  SELECT bool_or(owner_id = claimant AND kind = reservation_kind(NEW.kind) AND
         (encrypted OR current_setting('milestones.replace_owner', true) IS NOT DISTINCT FROM claimant::text))
  INTO matches FROM record_reservations WHERE id = NEW.id;
  IF matches IS NULL THEN
    INSERT INTO record_reservations (id, owner_id, kind)
    VALUES (NEW.id, claimant, reservation_kind(NEW.kind))
    ON CONFLICT (id, owner_id, kind) DO NOTHING;
  ELSIF NOT matches THEN
    RAISE unique_violation USING CONSTRAINT = 'record_reservations_id',
      MESSAGE = 'A planning record ID is already reserved';
  END IF;
  RETURN NEW;
END;
$$;

-- AFTER INSERT sees only rows that an upsert created. A removal can arrive before the space has the
-- live record, and must not reserve the ID.
CREATE TRIGGER reserve_record_id AFTER INSERT ON records
FOR EACH ROW EXECUTE FUNCTION reserve_record_id();
CREATE TRIGGER reserve_record_id AFTER INSERT ON sealed_records
FOR EACH ROW WHEN (NOT NEW.removed AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();
CREATE TRIGGER reserve_revived_record_id AFTER UPDATE ON sealed_records
FOR EACH ROW WHEN (OLD.removed AND NOT NEW.removed AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();

-- A cluster-level readonly role may already have default grants in this
-- database. Apply the same restrictions as the reporting registry.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE assistant_project_preferences, assistant_replies, mcp_actions, mcp_connections, mcp_settings,
      members, muted_projects, notification_settings, notifications, project_access,
      record_reservations, retired_attachments, sealed_access, sealed_accounts, sealed_files, sealed_members,
      sealed_records, sealed_spaces, status_updates, task_comments, taskies_recurrence, taskies_time,
      work_assignees FROM readonly;
    IF has_table_privilege('readonly', 'public.labels', 'SELECT') THEN
      REVOKE SELECT ON TABLE labels FROM readonly;
      GRANT SELECT (color, id, owner_id, project_id, kind, name, description) ON TABLE labels TO readonly;
    END IF;
  END IF;
END
$$;
