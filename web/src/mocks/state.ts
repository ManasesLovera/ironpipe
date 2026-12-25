import { createData } from "./data";

/**
 * Which first screen the mock server gives. In the browser console:
 * `localStorage.setItem("ironpipe.mock", "signed-out")`, then reload.
 */
export type MockSession = "fresh" | "signed-out" | "signed-in";

const KEY = "ironpipe.mock";

function stored(): MockSession {
  const value = localStorage.getItem(KEY);
  return value === "fresh" || value === "signed-out" ? value : "signed-in";
}

export let data = createData();
export let session: MockSession = stored();

export function setSession(next: MockSession) {
  session = next;
  localStorage.setItem(KEY, next);
}

export function resetMocks(next: MockSession = "signed-in") {
  data = createData();
  setSession(next);
}
