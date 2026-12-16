import { REQUEST_ID_HEADER } from "@milestones/contracts";
import { readError } from "@web/api/errors";
import { API_URL } from "@web/config";
import { log } from "@web/logging";

type ResponseSchema<T> = {
  parse: (data: unknown) => T;
};

export async function apiFetch<T>(path: string, schema?: ResponseSchema<T>): Promise<T> {
  const res = await fetch(`${API_URL}${path}`, {
    headers: { [REQUEST_ID_HEADER]: crypto.randomUUID() },
  });

  if (!res.ok) {
    const error = await readError(res);
    log("warn", "web.api.request.failed", {
      path,
      status: error.status,
      code: error.code,
      requestId: error.requestId,
    });
    throw error;
  }

  const data: unknown = await res.json();
  return schema ? schema.parse(data) : (data as T);
}
