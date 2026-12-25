import {
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  Outlet,
  type RouterHistory,
} from "@tanstack/react-router";

import { AppShell } from "@/components/app/AppShell";
import { CredentialsPage } from "@/pages/credentials";
import { EditorPage } from "@/pages/editor";
import { RunsPage } from "@/pages/runs";
import { SettingsPage } from "@/pages/settings";
import { SetupPage } from "@/pages/setup";
import { SignInPage } from "@/pages/signin";
import { VariablesPage } from "@/pages/variables";
import { WorkflowsPage } from "@/pages/workflows";

const rootRoute = createRootRoute({ component: Outlet });

// Sign-in and setup are shown without the app shell.
const signInRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/signin",
  component: SignInPage,
});
const setupRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/setup",
  component: SetupPage,
});

const shellRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: "shell",
  component: AppShell,
});
const page = <const Path extends string>(path: Path, component: () => React.ReactNode) =>
  createRoute({ getParentRoute: () => shellRoute, path, component });

const galleryRoutes = import.meta.env.DEV
  ? [
      createRoute({
        getParentRoute: () => rootRoute,
        path: "/gallery",
        component: lazyRouteComponent(() => import("@/components/app/Gallery"), "Gallery"),
      }),
    ]
  : [];

const routeTree = rootRoute.addChildren([
  signInRoute,
  setupRoute,
  shellRoute.addChildren([
    page("/", WorkflowsPage),
    page("/workflows/$workflowId", EditorPage),
    page("/workflows/$workflowId/runs", RunsPage),
    page("/runs", RunsPage),
    page("/runs/$runId", RunsPage),
    page("/credentials", CredentialsPage),
    page("/variables", VariablesPage),
    page("/settings", SettingsPage),
  ]),
  ...galleryRoutes,
]);

export function createAppRouter(history?: RouterHistory) {
  return createRouter({ routeTree, history });
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createAppRouter>;
  }
}
