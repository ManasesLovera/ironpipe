import type { ReactNode } from "react";

import { Brand } from "@/components/app/Brand";

/** One centered card, for screens shown before signing in. */
export function AuthLayout({ title, description, children }: { title: string; description?: string; children: ReactNode }) {
  return (
    <main className="flex min-h-dvh flex-col items-center justify-center gap-6 px-4 py-8">
      <Brand />
      <div className="w-full max-w-[400px] rounded-lg border bg-panel p-6">
        <h1 className="text-xl font-semibold">{title}</h1>
        {description && <p className="mt-1 text-muted-foreground">{description}</p>}
        <div className="mt-6">{children}</div>
      </div>
    </main>
  );
}
