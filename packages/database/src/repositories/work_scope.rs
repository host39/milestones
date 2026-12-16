macro_rules! live_target {
    () => {
        "EXISTS (
            SELECT 1 FROM work_items w JOIN records r USING (owner_id, id, kind)
            JOIN records p ON p.id = w.project_id AND p.owner_id = w.owner_id AND p.kind = 'project'
            WHERE w.owner_id = $1 AND w.project_id = $2 AND w.parent_id IS NOT DISTINCT FROM $3
              AND w.id = $4 AND r.deleted_at IS NULL AND p.deleted_at IS NULL
              AND ($3 IS NULL OR EXISTS (
                  SELECT 1 FROM records t WHERE t.owner_id = $1 AND t.id = $3
                    AND t.kind = 'task' AND t.deleted_at IS NULL))) "
    };
}

pub(crate) use live_target;

pub(crate) const TARGET: &str = concat!("SELECT ", live_target!());

macro_rules! scoped {
    ($query:expr,$owner:expr,$scope:ident) => {
        $query
            .bind($owner)
            .bind($scope.parent.project_id())
            .bind($scope.parent.task_id())
            .bind($scope.item_id)
    };
}

pub(crate) use scoped;
