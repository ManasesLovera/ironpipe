/**
 * Starts the mock API in the browser. Run `VITE_MOCKS=true bun run --filter web dev`.
 * Only `main.tsx` imports this, and only in development, so it is not bundled.
 */
export async function startMocks(): Promise<void> {
  const [{ setupWorker }, { handlers }] = await Promise.all([
    import("msw/browser"),
    import("./handlers"),
  ]);
  await setupWorker(...handlers).start({ onUnhandledFrame: "bypass", quiet: true });
}
