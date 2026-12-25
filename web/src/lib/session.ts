import { useQuery } from "@tanstack/react-query";

import { api } from "@/lib/api";

export const meQuery = { queryKey: ["me"], queryFn: ({ signal }: { signal: AbortSignal }) => api.me(signal) };
export const setupQuery = {
  queryKey: ["setup"],
  queryFn: ({ signal }: { signal: AbortSignal }) => api.setupState(signal),
};

export const useMe = () => useQuery(meQuery);
export const useSetupState = () => useQuery(setupQuery);

const RETURN_TO = "ironpipe.return-to";

/** Remembers where to go after signing in. */
export function rememberReturnTo(path: string) {
  try {
    sessionStorage.setItem(RETURN_TO, path);
  } catch {
    // Signing in then opens the workflow list.
  }
}

/** Only paths inside the app are followed. */
export function returnTo(): string {
  let path: string | null = null;
  try {
    path = sessionStorage.getItem(RETURN_TO);
  } catch {
    // Fall through to the workflow list.
  }
  return path && /^\/(?![/\\])/.test(path) && !/^\/(signin|setup)\b/.test(path) ? path : "/";
}
