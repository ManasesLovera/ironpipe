import "@/components/app/test-env";

import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { render, screen } from "@testing-library/preact";
import { describe, expect, it } from "vitest";

import { Providers } from "@/components/app/Providers";
import { createAppRouter } from "@/router";

function routerAt(path: string) {
  return createAppRouter(createMemoryHistory({ initialEntries: [path] }));
}

describe("routes", () => {
  it.each([
    ["/signin", "/signin"],
    ["/setup", "/setup"],
    ["/", "/shell/"],
    ["/workflows/abc", "/shell/workflows/$workflowId"],
    ["/workflows/abc/runs", "/shell/workflows/$workflowId/runs"],
    ["/runs", "/shell/runs"],
    ["/runs/abc", "/shell/runs/$runId"],
    ["/credentials", "/shell/credentials"],
    ["/variables", "/shell/variables"],
    ["/settings", "/shell/settings"],
  ])("matches %s", async (path, routeId) => {
    const router = routerAt(path);
    await router.load();

    expect(router.state.matches.at(-1)?.routeId).toBe(routeId);
  });

  it("renders a page inside the app", async () => {
    render(
      <Providers>
        <RouterProvider router={routerAt("/")} />
      </Providers>,
    );

    expect(await screen.findByRole("main")).toBeInTheDocument();
  });
});
