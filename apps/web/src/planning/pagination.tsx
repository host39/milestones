export const pageSize = 20;

export function Pagination({
  offset,
  total,
  select,
  disabled,
}: {
  offset: number;
  total: number;
  select: (offset: number) => void;
  disabled?: boolean;
}) {
  if (!offset && total <= pageSize) return null;
  return (
    <div className="form-actions">
      <button
        type="button"
        className="control"
        disabled={disabled || offset === 0}
        onClick={() => select(offset - pageSize)}
      >
        Previous
      </button>
      <button
        type="button"
        className="control"
        disabled={disabled || total <= offset + pageSize}
        onClick={() => select(offset + pageSize)}
      >
        Next
      </button>
    </div>
  );
}
