export const sharingPageSize = 20;

export function SharingPagination({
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
  if (!offset && total <= sharingPageSize) return null;
  return (
    <div className="form-actions">
      <button
        type="button"
        className="control"
        disabled={disabled || offset === 0}
        onClick={() => select(offset - sharingPageSize)}
      >
        Previous
      </button>
      <button
        type="button"
        className="control"
        disabled={disabled || total <= offset + sharingPageSize}
        onClick={() => select(offset + sharingPageSize)}
      >
        Next
      </button>
    </div>
  );
}
