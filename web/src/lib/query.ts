import { QueryClient } from "@tanstack/react-query";

import { ApiError } from "@/lib/api/http";

/** Retries only what may succeed on a second try. */
export function createQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 10_000,
        retry: (failures, error) =>
          failures < 2 && !(error instanceof ApiError && error.status >= 400 && error.status < 500),
      },
    },
  });
}
