import { MonitorIcon, MoonIcon, SunIcon, type LucideIcon } from "lucide-react";

import { setTheme, useTheme, type Theme } from "@/lib/theme";
import { cn } from "@/lib/utils";

import { SettingsSection } from "./Sections";

const OPTIONS: { value: Theme; label: string; description: string; icon: LucideIcon }[] = [
  { value: "light", label: "Light", description: "Always use the light theme.", icon: SunIcon },
  { value: "dark", label: "Dark", description: "Always use the dark theme.", icon: MoonIcon },
  { value: "system", label: "System", description: "Follow your device setting.", icon: MonitorIcon },
];

export function AppearanceSettings() {
  const theme = useTheme();
  return (
    <SettingsSection
      title="Appearance"
      description="The theme applies immediately on this device."
    >
      <fieldset>
        <legend className="mb-2 text-sm font-medium">Theme</legend>
        <div className="grid gap-2 sm:grid-cols-3">
          {OPTIONS.map((option) => {
            const selected = theme === option.value;
            const Icon = option.icon;
            return (
              <label
                key={option.value}
                className={cn(
                  "flex cursor-pointer items-start gap-2 rounded-md border p-3 text-sm",
                  selected
                    ? "border-ring bg-muted"
                    : "border-border bg-card hover:bg-muted",
                )}
              >
                <input
                  type="radio"
                  name="theme"
                  value={option.value}
                  checked={selected}
                  onChange={() => setTheme(option.value)}
                  className="mt-0.5 accent-primary"
                />
                <span className="min-w-0">
                  <span className="flex items-center gap-1.5 font-medium">
                    <Icon aria-hidden className="size-4" />
                    {option.label}
                  </span>
                  <span className="mt-0.5 block text-xs text-muted-foreground">
                    {option.description}
                  </span>
                </span>
              </label>
            );
          })}
        </div>
      </fieldset>
    </SettingsSection>
  );
}
