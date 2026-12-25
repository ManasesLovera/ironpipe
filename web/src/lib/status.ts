import { createStore } from "@/lib/store";

/** True after a request could not reach the server, until one succeeds. */
export const connectionLost = createStore(false);

/** True after the server answered 401 to a request that needs a session. */
export const sessionExpired = createStore(false);
