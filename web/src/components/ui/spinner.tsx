import { cn } from "cn"
import { LoaderCircleIcon } from "lucide-react"

/** A centered loading indicator with text for screen readers. */
export function Loading({ label = "Loading", className }: { label?: string; className?: string }) {
  return (
    <div role="status" className={cn("flex items-center justify-center gap-2 p-8 text-muted-foreground", className)}>
      <LoaderCircleIcon aria-hidden className="size-4 motion-safe:animate-spin" />
      {label}
    </div>
  )
}
