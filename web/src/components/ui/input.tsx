import * as React from "react"
import { cn } from "cn"

const Input = React.forwardRef<
  HTMLInputElement,
  React.ComponentPropsWithoutRef<"input">
>(function Input({ className, type, autoFocus, ...props }, ref) {
  const localRef = React.useRef<HTMLInputElement | null>(null)
  React.useLayoutEffect(() => {
    if (autoFocus) localRef.current?.focus()
  }, [autoFocus])

  return (
    <input
      ref={(node) => {
        localRef.current = node
        if (typeof ref === "function") ref(node)
        else if (ref) ref.current = node
      }}
      type={type}
      autoFocus={autoFocus}
      data-slot="input"
      className={cn(
        "h-[34px] w-full min-w-0 rounded-md border border-input bg-card px-2.5 py-1 text-base transition-colors file:inline-flex file:h-6 file:border-0 file:bg-transparent file:text-sm file:font-medium file:text-foreground placeholder:text-muted-foreground disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive",
        className
      )}
      {...props}
    />
  )
})

export { Input }
