import { QueryClientProvider } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";

import { ConnectionBanner } from "@/components/app/ConnectionBanner";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createQueryClient } from "@/lib/query";
import "@/lib/theme"; // Applies the saved theme before the first render.

/** App-wide context. */
export function Providers({ children }: { children: ReactNode }) {
  const [queryClient] = useState(createQueryClient);
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider>
        <ConnectionBanner />
        {children}
        <Toaster />
      </TooltipProvider>
    </QueryClientProvider>
  );
}
