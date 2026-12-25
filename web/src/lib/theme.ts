import { createStore } from "@/lib/store";

export type Theme = "light" | "dark" | "system";

const KEY = "ironpipe.theme";

function stored(): Theme {
  try {
    const value = localStorage.getItem(KEY);
    return value === "light" || value === "dark" ? value : "system";
  } catch {
    return "system"; // Storage can be blocked.
  }
}

/** "system" sets no class, so `color-scheme: light dark` follows the OS. */
function apply(theme: Theme) {
  const root = document.documentElement;
  root.classList.toggle("light", theme === "light");
  root.classList.toggle("dark", theme === "dark");
}

const store = createStore<Theme>(stored());
apply(store.get());

export function setTheme(theme: Theme) {
  try {
    localStorage.setItem(KEY, theme);
  } catch {
    // The choice then lasts until the page is closed.
  }
  apply(theme);
  store.set(theme);
}

export const useTheme = store.use;
