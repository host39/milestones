import { type ErrorResponse, errorResponseSchema, REQUEST_ID_HEADER } from "@milestones/contracts";

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code?: string,
    readonly requestId?: string,
    readonly field?: string,
    readonly details?: ErrorResponse["details"]
  ) {
    super(message);
    this.name = "ApiError";
  }
}

export async function readError(res: Response): Promise<ApiError> {
  const requestId = res.headers.get(REQUEST_ID_HEADER) ?? undefined;
  const data: unknown = await res.json().catch((error: unknown) => {
    if (!(error instanceof SyntaxError)) throw error;
    return undefined;
  });
  const parsed = errorResponseSchema.safeParse(data);
  const message = parsed.success ? parsed.data.error : `Request failed with status ${res.status}`;
  return new ApiError(
    message,
    res.status,
    parsed.data?.code,
    requestId,
    parsed.data?.field,
    parsed.data?.details
  );
}
