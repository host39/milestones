-- IDs are stored as UUID bytes. Timestamps are signed Unix microseconds.
CREATE TABLE records (
    id BLOB NOT NULL PRIMARY KEY CHECK (
        length(id) = 16
        AND substr(hex(id), 13, 1) = '7'
        AND substr(hex(id), 17, 1) IN ('8', '9', 'A', 'B')
    ),
    owner_id BLOB NOT NULL CHECK (length(owner_id) = 16 AND owner_id <> zeroblob(16)),
    kind TEXT NOT NULL CHECK (kind IN ('goal', 'project', 'project_view', 'project_field', 'task', 'subtask', 'attachment', 'label', 'label_assignment', 'dependency')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at INTEGER CHECK (deleted_at IS NULL OR deleted_at = updated_at),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0),
    UNIQUE (owner_id, id, kind)
) STRICT;

-- Imported deletion history has no work_items content. Retain only the
-- scoped activity path, with references to live or deleted identities.
CREATE TABLE deleted_work_scope (
    id BLOB PRIMARY KEY NOT NULL,
    owner_id BLOB NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('task', 'subtask')),
    project_id BLOB NOT NULL,
    project_kind TEXT NOT NULL DEFAULT 'project' CHECK (project_kind = 'project'),
    parent_id BLOB,
    parent_kind TEXT NOT NULL DEFAULT 'task' CHECK (parent_kind = 'task'),
    CHECK ((kind = 'task') = (parent_id IS NULL)),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, project_id, project_kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, parent_id, parent_kind) REFERENCES records (owner_id, id, kind)
) STRICT;

CREATE TABLE goals (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    kind TEXT NOT NULL DEFAULT 'goal' CHECK (kind = 'goal'),
    title TEXT NOT NULL CHECK (
        length(title) BETWEEN 1 AND 160 AND trim(title) <> '' AND instr(title, char(0)) = 0
    ),
    description TEXT NOT NULL DEFAULT '',
    icon TEXT NOT NULL DEFAULT '',
    color INTEGER CHECK (color BETWEEN 0 AND 16777215),
    sort_order INTEGER NOT NULL DEFAULT 0 CHECK (sort_order BETWEEN 0 AND 4294967295),
    UNIQUE (owner_id, id),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind)
) STRICT;

-- Current writes are user-authored in that user's own namespace.
-- Retain only field flags, never the user's content.
CREATE TABLE record_activity (
    revision    INTEGER NOT NULL CHECK (revision > 0),
    occurred_at INTEGER NOT NULL,
    owner_id    BLOB NOT NULL,
    record_id   BLOB NOT NULL,
    user_id     BLOB NOT NULL CHECK (user_id = owner_id),
    title       INTEGER NOT NULL DEFAULT 0 CHECK (title IN (0, 1)),
    description INTEGER NOT NULL DEFAULT 0 CHECK (description IN (0, 1)),
    icon        INTEGER NOT NULL DEFAULT 0 CHECK (icon IN (0, 1)),
    color       INTEGER NOT NULL DEFAULT 0 CHECK (color IN (0, 1)),
    sort_order  INTEGER NOT NULL DEFAULT 0 CHECK (sort_order IN (0, 1)),
    goal_link   INTEGER NOT NULL DEFAULT 0 CHECK (goal_link IN (0, 1)),
    readme      INTEGER NOT NULL DEFAULT 0 CHECK (readme IN (0, 1)),
    start_date  INTEGER NOT NULL DEFAULT 0 CHECK (start_date IN (0, 1)),
    end_date    INTEGER NOT NULL DEFAULT 0 CHECK (end_date IN (0, 1)),
    archived    INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    status      INTEGER NOT NULL DEFAULT 0 CHECK (status IN (0, 1)),
    progress    INTEGER NOT NULL DEFAULT 0 CHECK (progress IN (0, 1)),
    views       INTEGER NOT NULL DEFAULT 0 CHECK (views IN (0, 1)),
    deleted     INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    priority    INTEGER NOT NULL DEFAULT 0 CHECK (priority IN (0, 1)),
    estimate    INTEGER NOT NULL DEFAULT 0 CHECK (estimate IN (0, 1)),
    tracked_minutes INTEGER NOT NULL DEFAULT 0 CHECK (tracked_minutes IN (0, 1)),
    fields          INTEGER NOT NULL DEFAULT 0 CHECK (fields IN (0, 1)),
    custom_fields   INTEGER NOT NULL DEFAULT 0 CHECK (custom_fields IN (0, 1)),
    links           INTEGER NOT NULL DEFAULT 0 CHECK (links IN (0, 1)),
    kind        TEXT NOT NULL CHECK (kind IN ('goal', 'project', 'task', 'subtask')),
    CHECK (title OR description OR icon OR color OR sort_order OR goal_link OR readme
           OR start_date OR end_date OR archived OR status OR progress OR views OR deleted
           OR priority OR estimate OR tracked_minutes OR fields OR custom_fields OR links),
    CHECK (NOT fields OR kind = 'project'),
    CHECK (NOT custom_fields OR kind = 'task'),
    CHECK (NOT links OR kind IN ('task', 'subtask')),
    PRIMARY KEY (owner_id, record_id, revision),
    FOREIGN KEY (owner_id, record_id, kind) REFERENCES records (owner_id, id, kind)
) STRICT;

CREATE TRIGGER immutable_activity_update BEFORE UPDATE ON record_activity
BEGIN
    SELECT RAISE(ABORT, 'Activity is append-only');
END;
CREATE TRIGGER immutable_activity_delete BEFORE DELETE ON record_activity
BEGIN
    SELECT RAISE(ABORT, 'Activity is append-only');
END;
-- SQLite REPLACE can skip DELETE triggers when recursive triggers are disabled.
CREATE TRIGGER immutable_activity_replace BEFORE INSERT ON record_activity
WHEN EXISTS (SELECT 1 FROM record_activity
             WHERE owner_id = NEW.owner_id AND record_id = NEW.record_id AND revision = NEW.revision)
BEGIN
    SELECT RAISE(ABORT, 'Activity already exists');
END;

-- Round-trip each supplied date through SQLite normalization. IS rejects even invalid
-- inputs for which date() returns NULL, while accepting canonical leap days.
CREATE TABLE projects (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    kind TEXT NOT NULL DEFAULT 'project' CHECK (kind = 'project'),
    goal_id BLOB,
    title TEXT NOT NULL CHECK (
        length(title) BETWEEN 1 AND 160 AND trim(title) <> '' AND instr(title, char(0)) = 0
    ),
    short_description TEXT NOT NULL DEFAULT '',
    readme TEXT NOT NULL DEFAULT '',
    icon TEXT NOT NULL DEFAULT '',
    color INTEGER CHECK (color BETWEEN 0 AND 16777215),
    start_date TEXT CHECK (start_date IS NULL OR (
        start_date BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(start_date, '+0 days') IS start_date
    )),
    end_date TEXT CHECK (end_date IS NULL OR (
        end_date BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(end_date, '+0 days') IS end_date
    )),
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'in_progress', 'completed')),
    UNIQUE (owner_id, id),
    CHECK (start_date IS NULL OR end_date IS NULL OR start_date <= end_date),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, goal_id) REFERENCES goals (owner_id, id)
) STRICT;

CREATE INDEX projects_goal_idx ON projects (owner_id, goal_id);

CREATE TABLE project_fields (
    sort_order INTEGER NOT NULL CHECK (sort_order BETWEEN 0 AND 4294967295),
    auto_duration_days INTEGER,
    auto_break_days INTEGER,
    id         BLOB NOT NULL PRIMARY KEY,
    owner_id   BLOB NOT NULL,
    project_id BLOB NOT NULL,
    kind       TEXT NOT NULL DEFAULT 'project_field' CHECK (kind = 'project_field'),
    title      TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 160 AND trim(title) <> '' AND instr(title, char(0)) = 0),
    field_type TEXT NOT NULL CHECK (field_type IN ('text', 'number', 'date', 'single_select', 'iteration')),
    unit       TEXT CHECK (unit IS NULL OR field_type = 'number' AND length(unit) BETWEEN 1 AND 16 AND trim(unit) <> '' AND instr(unit, char(0)) = 0),
    CHECK ((auto_duration_days IS NULL AND auto_break_days IS NULL)
        OR (field_type = 'iteration' AND auto_duration_days IS NOT NULL AND auto_break_days IS NOT NULL
            AND auto_duration_days BETWEEN 1 AND 366 AND auto_break_days BETWEEN 0 AND 365)),
    UNIQUE (owner_id, project_id, id),
    UNIQUE (owner_id, project_id, id, field_type),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id)
) STRICT;

CREATE INDEX project_fields_order_idx ON project_fields (owner_id, project_id, sort_order, id);

-- A retired option keeps its ID only while a deleted task still refers to it.
CREATE TABLE project_field_options (
    sort_order INTEGER CHECK (sort_order BETWEEN 0 AND 31),
    color INTEGER NOT NULL CHECK (color BETWEEN 0 AND 16777215),
    owner_id BLOB NOT NULL,
    project_id BLOB NOT NULL,
    field_id BLOB NOT NULL,
    id BLOB NOT NULL,
    field_type TEXT NOT NULL DEFAULT 'single_select' CHECK (field_type = 'single_select'),
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64 AND trim(name) <> '' AND instr(name, char(0)) = 0),
    description TEXT NOT NULL CHECK (length(description) <= 256 AND instr(description, char(0)) = 0),
    PRIMARY KEY (owner_id, project_id, field_id, id),
    UNIQUE (owner_id, project_id, field_id, sort_order),
    FOREIGN KEY (owner_id, project_id, field_id, field_type)
      REFERENCES project_fields (owner_id, project_id, id, field_type)
) STRICT;

-- Link each cycle to its predecessor's inclusive end, ruling out overlaps and missing cycles.
CREATE TABLE project_field_iterations (
    name TEXT CHECK (length(name) BETWEEN 1 AND 64 AND name = trim(name) AND instr(name, char(0)) = 0),
    ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 1 AND 3652059),
    previous_ordinal INTEGER GENERATED ALWAYS AS (NULLIF(ordinal - 1, 0)) STORED,
    duration_days INTEGER NOT NULL CHECK (duration_days BETWEEN 1 AND 366),
    first_date TEXT NOT NULL CHECK (first_date BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(first_date, '+0 days') IS first_date),
    last_date TEXT NOT NULL CHECK (last_date BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(last_date, '+0 days') IS last_date),
    previous_end TEXT,
    owner_id BLOB NOT NULL,
    project_id BLOB NOT NULL,
    field_id BLOB NOT NULL,
    id BLOB NOT NULL,
    field_type TEXT NOT NULL DEFAULT 'iteration' CHECK (field_type = 'iteration'),
    CHECK (duration_days = julianday(last_date) - julianday(first_date) + 1),
    CHECK ((ordinal = 1) = (previous_end IS NULL)),
    CHECK (first_date > previous_end),
    PRIMARY KEY (owner_id, project_id, field_id, id),
    UNIQUE (owner_id, project_id, field_id, ordinal),
    UNIQUE (owner_id, project_id, field_id, ordinal, last_date),
    FOREIGN KEY (owner_id, project_id, field_id, field_type)
      REFERENCES project_fields (owner_id, project_id, id, field_type),
    FOREIGN KEY (owner_id, project_id, field_id, previous_ordinal, previous_end)
      REFERENCES project_field_iterations (owner_id, project_id, field_id, ordinal, last_date)
) STRICT;

CREATE TABLE project_views (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    project_id BLOB NOT NULL,
    board_column_field_id BLOB,
    roadmap_start_field_id BLOB,
    roadmap_end_field_id BLOB,
    kind TEXT NOT NULL DEFAULT 'project_view' CHECK (kind = 'project_view'),
    title TEXT NOT NULL CHECK (
        length(title) BETWEEN 1 AND 160 AND trim(title) <> '' AND instr(title, char(0)) = 0
    ),
    layout TEXT NOT NULL CHECK (layout IN ('table', 'board', 'roadmap')),
    board_swimlane TEXT NOT NULL DEFAULT 'none' CHECK (board_swimlane IN ('none', 'priority')),
    task_filter TEXT NOT NULL DEFAULT '' CHECK (length(task_filter) <= 2048 AND instr(task_filter, char(0)) = 0),
    sort_field TEXT CHECK (sort_field IN ('title', 'status', 'priority', 'start', 'due')),
    sort_direction TEXT CHECK (sort_direction IN ('asc', 'desc')),
    then_field TEXT CHECK (then_field IN ('title', 'status', 'priority', 'start', 'due')),
    then_direction TEXT CHECK (then_direction IN ('asc', 'desc')),
    sort_order INTEGER NOT NULL CHECK (sort_order BETWEEN 0 AND 4294967295),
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
) STRICT;

CREATE INDEX project_views_order_idx ON project_views (owner_id, project_id, sort_order, id);
CREATE INDEX project_views_board_field_idx ON project_views (owner_id, project_id, board_column_field_id)
  WHERE board_column_field_id IS NOT NULL;

CREATE TABLE view_visible_fields (
  owner_id BLOB NOT NULL,
  project_id BLOB NOT NULL,
  view_id BLOB NOT NULL,
  field_id BLOB NOT NULL,
  PRIMARY KEY (owner_id, project_id, view_id, field_id),
  FOREIGN KEY (owner_id, project_id, view_id) REFERENCES project_views (owner_id, project_id, id),
  FOREIGN KEY (owner_id, project_id, field_id) REFERENCES project_fields (owner_id, project_id, id)
) STRICT;

CREATE INDEX view_visible_fields_field_idx ON view_visible_fields (owner_id, project_id, field_id);

CREATE TABLE board_wip_limits (
  max_items integer NOT NULL CHECK (max_items BETWEEN 0 AND 100000),
  owner_id BLOB NOT NULL,
  project_id BLOB NOT NULL,
  view_id BLOB NOT NULL,
  lane_id BLOB NOT NULL,
  lane_kind text NOT NULL CHECK (lane_kind IN ('todo','in_progress','done','single_select','iteration','unassigned')),
  CHECK ((lane_id <> zeroblob(16)) = (lane_kind IN ('single_select','iteration'))),
  PRIMARY KEY (owner_id, project_id, view_id, lane_kind, lane_id),
  FOREIGN KEY (owner_id, project_id, view_id) REFERENCES project_views (owner_id, project_id, id)
) STRICT;

CREATE TABLE work_items (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('task', 'subtask')),
    project_id BLOB NOT NULL,
    parent_id BLOB,
    parent_kind TEXT NOT NULL DEFAULT 'task' CHECK (parent_kind = 'task'),
    title TEXT NOT NULL CHECK (
        length(title) BETWEEN 1 AND 160 AND trim(title) <> '' AND instr(title, char(0)) = 0
    ),
    title_key TEXT COLLATE BINARY NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'done')),
    priority TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('low', 'medium', 'high', 'urgent')),
    start_date TEXT CHECK (start_date IS NULL OR (
        start_date BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(start_date, '+0 days') IS start_date
    )),
    due_date TEXT CHECK (due_date IS NULL OR (
        due_date BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(due_date, '+0 days') IS due_date
    )),
    estimate_points REAL CHECK (estimate_points BETWEEN 0 AND 100000),
    tracked_minutes INTEGER CHECK (tracked_minutes BETWEEN 0 AND 4294967295),
    sort_order INTEGER NOT NULL DEFAULT 0 CHECK (sort_order BETWEEN 0 AND 4294967295),
    UNIQUE (owner_id, project_id, id, kind),
    CHECK ((kind = 'task' AND parent_id IS NULL) OR (kind = 'subtask' AND parent_id IS NOT NULL)),
    CHECK (start_date IS NULL OR due_date IS NULL OR start_date <= due_date),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id),
    FOREIGN KEY (owner_id, project_id, parent_id, parent_kind)
        REFERENCES work_items (owner_id, project_id, id, kind)
) STRICT;

CREATE INDEX work_items_parent_idx ON work_items (owner_id, project_id, parent_id);

CREATE TABLE work_links (
    position   INTEGER NOT NULL CHECK (position BETWEEN 0 AND 31),
    owner_id   BLOB    NOT NULL,
    project_id BLOB    NOT NULL,
    work_id    BLOB    NOT NULL,
    kind       TEXT    NOT NULL CHECK (kind IN ('task', 'subtask')),
    app        TEXT    NOT NULL CHECK (app IN ('taskies', 'habits', 'milestones')),
    server     TEXT    NOT NULL CHECK (length(CAST(server AS BLOB)) BETWEEN 1 AND 2048),
    remote_id  TEXT    NOT NULL CHECK (length(remote_id) BETWEEN 1 AND 200),
    PRIMARY KEY (owner_id, work_id, position),
    FOREIGN KEY (owner_id, project_id, work_id, kind)
      REFERENCES work_items (owner_id, project_id, id, kind)
) STRICT;

CREATE TABLE task_field_values (
    number_value REAL CHECK (number_value BETWEEN -1.7976931348623157e308 AND 1.7976931348623157e308),
    date_value   TEXT CHECK (date_value IS NULL OR (date_value BETWEEN '0001-01-01' AND '9999-12-31'
        AND date(date_value, '+0 days') IS date_value)),
    owner_id     BLOB NOT NULL,
    project_id   BLOB NOT NULL,
    task_id      BLOB NOT NULL,
    field_id     BLOB NOT NULL,
    option_id    BLOB,
    iteration_id BLOB,
    task_kind    TEXT NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
    field_type   TEXT NOT NULL,
    text_value   TEXT CHECK (length(text_value) <= 4096 AND instr(text_value, char(0)) = 0),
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
) STRICT;

CREATE INDEX task_field_values_field_idx ON task_field_values (owner_id, project_id, field_id, option_id);

CREATE TABLE view_task_order (
    owner_id BLOB NOT NULL,
    project_id BLOB NOT NULL,
    view_id BLOB NOT NULL,
    task_id BLOB NOT NULL,
    task_kind TEXT NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
    rank INTEGER NOT NULL,
    PRIMARY KEY (owner_id, project_id, view_id, task_id),
    FOREIGN KEY (owner_id, project_id, view_id) REFERENCES project_views (owner_id, project_id, id),
    FOREIGN KEY (owner_id, project_id, task_id, task_kind)
        REFERENCES work_items (owner_id, project_id, id, kind)
) STRICT;

CREATE INDEX view_task_order_task_idx ON view_task_order (owner_id, project_id, task_id);

CREATE TABLE attachments (
    id BLOB NOT NULL PRIMARY KEY,
    file_id BLOB NOT NULL UNIQUE CHECK (
        length(file_id) = 16
        AND substr(hex(file_id), 13, 1) = '7'
        AND substr(hex(file_id), 17, 1) IN ('8', '9', 'A', 'B')
    ),
    owner_id BLOB NOT NULL,
    project_id BLOB NOT NULL,
    work_id BLOB NOT NULL,
    kind TEXT NOT NULL DEFAULT 'attachment' CHECK (kind = 'attachment'),
    work_kind TEXT NOT NULL CHECK (work_kind IN ('task', 'subtask')),
    file_name TEXT NOT NULL CHECK (
        trim(file_name) NOT IN ('', '.', '..') AND instr(file_name, char(0)) = 0
        AND instr(file_name, '/') = 0 AND instr(file_name, char(92)) = 0
        AND instr(file_name, ':') = 0
    ),
    media_type TEXT NOT NULL CHECK (trim(media_type) <> '' AND instr(media_type, char(0)) = 0),
    byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, project_id, work_id, work_kind)
        REFERENCES work_items (owner_id, project_id, id, kind)
) STRICT;

CREATE INDEX attachments_work_idx ON attachments (owner_id, project_id, work_id, id);

CREATE TABLE labels (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    project_id BLOB,
    kind TEXT NOT NULL DEFAULT 'label' CHECK (kind = 'label'),
    name TEXT NOT NULL CHECK (trim(name) <> '' AND instr(name, char(0)) = 0),
    color INTEGER NOT NULL CHECK (color BETWEEN 0 AND 16777215),
    description TEXT NOT NULL DEFAULT '' CHECK (instr(description, char(0)) = 0),
    UNIQUE (owner_id, id),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id)
) STRICT;

CREATE INDEX labels_project_idx ON labels (owner_id, project_id, id);

CREATE TABLE label_assignments (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    project_id BLOB NOT NULL,
    work_id BLOB NOT NULL,
    label_id BLOB NOT NULL,
    kind TEXT NOT NULL DEFAULT 'label_assignment' CHECK (kind = 'label_assignment'),
    work_kind TEXT NOT NULL CHECK (work_kind IN ('task', 'subtask')),
    active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, label_id) REFERENCES labels (owner_id, id),
    FOREIGN KEY (owner_id, project_id, work_id, work_kind)
        REFERENCES work_items (owner_id, project_id, id, kind)
) STRICT;

CREATE UNIQUE INDEX label_assignments_live_idx ON label_assignments (owner_id, work_id, label_id) WHERE active;
CREATE INDEX label_assignments_work_idx ON label_assignments (owner_id, project_id, work_id, id) WHERE active;
CREATE INDEX label_assignments_label_idx ON label_assignments (owner_id, label_id, id) WHERE active;

-- Keep the partial index in sync on both individual and cascading tombstones.
CREATE TRIGGER deactivate_label_assignment
AFTER UPDATE OF deleted_at ON records
FOR EACH ROW WHEN NEW.kind = 'label_assignment' AND OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL
BEGIN
    UPDATE label_assignments SET active = 0 WHERE id = NEW.id;
END;

CREATE TABLE dependencies (
    id BLOB NOT NULL PRIMARY KEY,
    owner_id BLOB NOT NULL,
    kind TEXT NOT NULL DEFAULT 'dependency' CHECK (kind = 'dependency'),
    blocker_id BLOB NOT NULL,
    blocker_kind TEXT NOT NULL CHECK (blocker_kind IN ('project', 'task', 'subtask')),
    blocked_id BLOB NOT NULL,
    blocked_kind TEXT NOT NULL CHECK (blocked_kind IN ('project', 'task', 'subtask')),
    active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    CHECK (blocker_id <> blocked_id),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, blocker_id, blocker_kind) REFERENCES records (owner_id, id, kind),
    FOREIGN KEY (owner_id, blocked_id, blocked_kind) REFERENCES records (owner_id, id, kind)
) STRICT;

CREATE UNIQUE INDEX dependencies_live_idx ON dependencies (owner_id, blocker_id, blocked_id) WHERE active;
CREATE INDEX dependencies_blocked_idx ON dependencies (owner_id, blocked_id) WHERE active;

CREATE TRIGGER deactivate_dependency
AFTER UPDATE OF deleted_at ON records
FOR EACH ROW WHEN NEW.kind = 'dependency' AND OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL
BEGIN
    UPDATE dependencies SET active = 0 WHERE owner_id = NEW.owner_id AND id = NEW.id;
END;

-- A named integer key keeps external FTS row IDs stable across VACUUM.
CREATE TABLE search_documents (
    doc_id INTEGER PRIMARY KEY,
    owner_id BLOB NOT NULL,
    id BLOB NOT NULL,
    kind TEXT NOT NULL,
    weight INTEGER NOT NULL,
    terms TEXT NOT NULL,
    UNIQUE (owner_id, id, weight),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind),
    CHECK ((kind IN ('goal', 'project', 'task') AND weight IN (1, 3))
           OR (kind = 'label' AND weight = 2))
) STRICT;

CREATE VIRTUAL TABLE search_index USING fts5(
    terms, content='search_documents', content_rowid='doc_id', tokenize='ascii'
);

CREATE TRIGGER index_document AFTER INSERT ON search_documents BEGIN
    INSERT INTO search_index(rowid, terms) VALUES (NEW.doc_id, NEW.terms);
END;

CREATE TRIGGER unindex_document AFTER DELETE ON search_documents BEGIN
    INSERT INTO search_index(search_index, rowid, terms) VALUES ('delete', OLD.doc_id, OLD.terms);
END;

CREATE TRIGGER reindex_document AFTER UPDATE ON search_documents BEGIN
    INSERT INTO search_index(search_index, rowid, terms) VALUES ('delete', OLD.doc_id, OLD.terms);
    INSERT INTO search_index(rowid, terms) VALUES (NEW.doc_id, NEW.terms);
END;

CREATE TRIGGER forget_document AFTER UPDATE OF deleted_at ON records
WHEN NEW.kind IN ('goal', 'project', 'task', 'label') AND OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL
BEGIN
    DELETE FROM search_documents WHERE owner_id = NEW.owner_id AND id = NEW.id;
END;

-- The single SQLite writer already serializes changes. STRICT prevents an
-- overflowing increment from silently turning the integer cursor into a REAL.
CREATE TABLE owner_changes (
    owner_id BLOB NOT NULL PRIMARY KEY CHECK (length(owner_id) = 16 AND owner_id <> zeroblob(16)),
    revision INTEGER NOT NULL CHECK (revision > 0)
) STRICT;

-- The latest committed position of each record, including tombstones.
-- Coalesce revisions here and read metadata from records in the same statement.
CREATE TABLE record_changes (
    seq      INTEGER NOT NULL CHECK (seq > 0),
    owner_id BLOB   NOT NULL,
    id       BLOB   NOT NULL,
    kind     TEXT   NOT NULL,
    PRIMARY KEY (owner_id, id, kind),
    UNIQUE (owner_id, seq),
    FOREIGN KEY (owner_id, id, kind) REFERENCES records (owner_id, id, kind)
) STRICT;

CREATE TRIGGER owner_record_inserted AFTER INSERT ON records
BEGIN
    INSERT INTO owner_changes (owner_id, revision) VALUES (NEW.owner_id, 1)
    ON CONFLICT (owner_id) DO UPDATE SET revision = revision + 1;
    INSERT INTO record_changes (owner_id, id, kind, seq)
    VALUES (NEW.owner_id, NEW.id, NEW.kind,
            (SELECT revision FROM owner_changes WHERE owner_id = NEW.owner_id));
END;

CREATE TRIGGER owner_record_changed AFTER UPDATE OF revision ON records
WHEN OLD.revision <> NEW.revision
BEGIN
    UPDATE owner_changes SET revision = revision + 1 WHERE owner_id = NEW.owner_id;
    UPDATE record_changes
    SET seq = (SELECT revision FROM owner_changes WHERE owner_id = NEW.owner_id)
    WHERE owner_id = NEW.owner_id AND id = NEW.id AND kind = NEW.kind;
END;
