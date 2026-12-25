import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";

import { api, type Settings } from "@/lib/api";

import { formatBytes } from "./format";
import { SettingsSection } from "./Sections";

/**
 * Optional information the server can include alongside settings. The settings
 * API currently returns only the four typed settings, so these stay optional
 * until the server reports them.
 */
interface SettingsInfo extends Settings {
  data_dir?: string;
  database_bytes?: number;
}

export function AboutSection() {
  const health = useQuery({
    queryKey: ["health"],
    queryFn: ({ signal }) => api.health(signal),
  });
  const settings = useQuery({
    queryKey: ["settings"],
    queryFn: ({ signal }) => api.settings(signal),
  });

  const info = settings.data as SettingsInfo | undefined;
  const dataDir =
    typeof info?.data_dir === "string" && info.data_dir.length > 0 ? info.data_dir : undefined;
  const databaseBytes =
    typeof info?.database_bytes === "number" && Number.isFinite(info.database_bytes)
      ? info.database_bytes
      : undefined;

  const pending = settings.isLoading ? "Loading…" : "Unavailable";
  const rows: { label: string; value: ReactNode }[] = [
    {
      label: "Version",
      value: health.data?.version ?? (health.error ? "Unavailable" : "Loading…"),
    },
    {
      label: "Data location",
      value: dataDir ? (
        <code className="font-mono text-sm break-all">{dataDir}</code>
      ) : settings.error ? (
        "Unavailable"
      ) : settings.isLoading ? (
        pending
      ) : (
        <span className="text-muted-foreground">Not reported by this server</span>
      ),
    },
    {
      label: "Database size",
      value:
        databaseBytes !== undefined ? (
          <span className="tabular-nums">{formatBytes(databaseBytes)}</span>
        ) : settings.error ? (
          "Unavailable"
        ) : settings.isLoading ? (
          pending
        ) : (
          <span className="text-muted-foreground">Not reported by this server</span>
        ),
    },
  ];

  return (
    <SettingsSection
      title="About"
      description="The server version and where it keeps its data."
    >
      <dl className="flex flex-col gap-3 text-sm">
        {rows.map((row) => (
          <div key={row.label} className="flex flex-col gap-0.5 sm:flex-row sm:gap-4">
            <dt className="text-muted-foreground sm:w-40 sm:shrink-0">{row.label}</dt>
            <dd className="min-w-0 break-words">{row.value}</dd>
          </div>
        ))}
      </dl>
    </SettingsSection>
  );
}
