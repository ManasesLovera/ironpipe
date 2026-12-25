import { RouterProvider } from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { Providers } from "@/components/app/Providers";
import { createAppRouter } from "@/router";

import "@/fonts.css";
import "@/styles/globals.css";

async function start() {
  if (import.meta.env.DEV && import.meta.env.VITE_MOCKS === "true") {
    const { startMocks } = await import("@/mocks");
    await startMocks();
  }

  const root = document.getElementById("root");
  if (!root) throw new Error("index.html has no #root element");

  createRoot(root).render(
    <StrictMode>
      <Providers>
        <RouterProvider router={createAppRouter()} />
      </Providers>
    </StrictMode>,
  );
}

void start();
