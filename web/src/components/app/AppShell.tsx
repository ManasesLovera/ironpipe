import { Outlet } from "@tanstack/react-router";

/** Layout around every signed-in screen. */
export function AppShell() {
  return (
    <main>
      <Outlet />
    </main>
  );
}
