import { useRef, useState, type ReactNode } from "react"

import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog"
import { Button } from "@/components/ui/button"

/**
 * Asks before something irreversible. Focus starts on Cancel, Esc closes, and
 * focus returns to the opener. A rejected `onConfirm` keeps the dialog open
 * and shows the error.
 */
export function ConfirmDialog({
  trigger,
  open: openProp,
  onOpenChange,
  title,
  description,
  confirmLabel,
  destructive = true,
  onConfirm,
}: {
  trigger?: ReactNode
  open?: boolean
  onOpenChange?: (open: boolean) => void
  /** Names the item affected. */
  title: string
  /** States the consequence. */
  description: string
  /** Names the action, such as "Delete workflow". */
  confirmLabel: string
  destructive?: boolean
  onConfirm: () => void | Promise<unknown>
}) {
  const [openState, setOpenState] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string>()
  const opener = useRef<HTMLElement | null>(null)
  const open = openProp ?? openState

  function change(next: boolean) {
    if (pending) return
    setError(undefined)
    setOpenState(next)
    onOpenChange?.(next)
  }

  async function confirm() {
    setPending(true)
    setError(undefined)
    try {
      await onConfirm()
      setOpenState(false)
      onOpenChange?.(false)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "That did not work. Try again.")
    } finally {
      setPending(false)
    }
  }

  return (
    <AlertDialog open={open} onOpenChange={change}>
      {trigger && <AlertDialogTrigger asChild>{trigger}</AlertDialogTrigger>}
      <AlertDialogContent
        // Without a trigger, Radix does not know where focus came from.
        onOpenAutoFocus={() => (opener.current = document.activeElement as HTMLElement)}
        onCloseAutoFocus={(event) => {
          if (trigger) return
          event.preventDefault()
          opener.current?.focus()
        }}
      >
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={pending}>Cancel</AlertDialogCancel>
          <Button variant={destructive ? "destructive" : "default"} loading={pending} onClick={confirm}>
            {confirmLabel}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
