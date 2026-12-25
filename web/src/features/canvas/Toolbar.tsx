import {
  LayoutDashboardIcon,
  MapIcon,
  MaximizeIcon,
  MinusIcon,
  PlusIcon,
  Redo2Icon,
  SquarePlusIcon,
  Undo2Icon,
  type LucideIcon,
} from "lucide-react";

import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";

export interface Tool {
  name: string;
  icon: LucideIcon;
  run: () => void;
  disabled?: boolean;
  pressed?: boolean;
}

export const TOOL_ICONS = {
  add: SquarePlusIcon,
  zoomOut: MinusIcon,
  zoomIn: PlusIcon,
  fit: MaximizeIcon,
  undo: Undo2Icon,
  redo: Redo2Icon,
  tidy: LayoutDashboardIcon,
  minimap: MapIcon,
};

export function Toolbar({ tools }: { tools: Tool[] }) {
  return (
    <TooltipProvider>
      <div role="toolbar" aria-label="Canvas" className="flex gap-0.5 rounded-lg border bg-panel p-0.5">
        {tools.map(({ name, icon: Icon, run, disabled, pressed }) => (
          <Tooltip key={name}>
            <TooltipTrigger asChild>
              <Button
                variant="ghost"
                size="icon"
                aria-label={name}
                aria-pressed={pressed}
                // Stays focusable, so using the last undo does not drop focus.
                aria-disabled={disabled || undefined}
                className={pressed ? "bg-muted" : undefined}
                onClick={() => !disabled && run()}
              >
                <Icon aria-hidden />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="top">{name}</TooltipContent>
          </Tooltip>
        ))}
      </div>
    </TooltipProvider>
  );
}
