import { cn } from "cn"
import {
  CircleCheckIcon,
  CircleIcon,
  CircleSlashIcon,
  CircleXIcon,
  ClockIcon,
  LoaderCircleIcon,
  TriangleAlertIcon,
  type LucideIcon,
} from "lucide-react"

import type { RunStatus, StepStatus } from "@/lib/api/types"

export type Status = RunStatus | StepStatus | "not_run" | "disabled" | "needs_setup"

const STATUSES: Record<Status, { word: string; icon: LucideIcon; color: string }> = {
  not_run: { word: "Not run", icon: CircleIcon, color: "text-muted-foreground" },
  queued: { word: "Queued", icon: ClockIcon, color: "text-muted-foreground" },
  running: { word: "Running", icon: LoaderCircleIcon, color: "text-running" },
  success: { word: "Success", icon: CircleCheckIcon, color: "text-success" },
  failed: { word: "Failed", icon: CircleXIcon, color: "text-failed" },
  waiting: { word: "Waiting", icon: ClockIcon, color: "text-waiting" },
  cancelled: { word: "Cancelled", icon: CircleSlashIcon, color: "text-muted-foreground" },
  skipped: { word: "Skipped", icon: CircleSlashIcon, color: "text-muted-foreground" },
  disabled: { word: "Skipped", icon: CircleSlashIcon, color: "text-muted-foreground" },
  needs_setup: { word: "Needs setup", icon: TriangleAlertIcon, color: "text-muted-foreground" },
}

/** An icon and a word, so status never depends on color. */
export function StatusLabel({
  status,
  badge = false,
  className,
}: {
  status: Status
  /** Outlined pill, for a status that stands outside a node or table. */
  badge?: boolean
  className?: string
}) {
  const { word, icon: Icon, color } = STATUSES[status]
  return (
    <span
      className={cn(
        "inline-flex w-fit items-center gap-1 text-xs font-medium whitespace-nowrap",
        badge && "rounded-full border px-2 py-0.5",
        color,
        className,
      )}
    >
      <Icon aria-hidden className={cn("size-3.5", status === "running" && "motion-safe:animate-spin")} />
      {word}
    </span>
  )
}
