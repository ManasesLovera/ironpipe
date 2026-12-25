import { useQueryClient } from "@tanstack/react-query";
import { Link, Navigate, Outlet, useLocation, useNavigate } from "@tanstack/react-router";
import {
  HistoryIcon,
  KeyRoundIcon,
  LogOutIcon,
  MenuIcon,
  SearchIcon,
  SettingsIcon,
  VariableIcon,
  WorkflowIcon,
} from "lucide-react";
import { useCallback, useMemo, useState } from "react";
import { toast } from "sonner";

import { Brand } from "@/components/app/Brand";
import { CommandMenu } from "@/components/app/CommandMenu";
import { QueryError } from "@/components/app/QueryError";
import { SessionExpiredDialog } from "@/components/app/SessionExpiredDialog";
import { THEMES, ThemeMenu } from "@/components/app/ThemeMenu";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError } from "@/lib/api";
import { useCommands, type Command } from "@/lib/commands";
import { rememberReturnTo, useMe } from "@/lib/session";
import { sessionExpired } from "@/lib/status";
import { setTheme } from "@/lib/theme";

const NAV = [
  { to: "/", label: "Workflows", icon: WorkflowIcon },
  { to: "/runs", label: "Runs", icon: HistoryIcon },
  { to: "/credentials", label: "Credentials", icon: KeyRoundIcon },
  { to: "/variables", label: "Variables", icon: VariableIcon },
  { to: "/settings", label: "Settings", icon: SettingsIcon },
] as const;

function NavLinks({ onNavigate }: { onNavigate?: () => void }) {
  const path = useLocation({ select: (location) => location.pathname });
  return NAV.map(({ to, label, icon: Icon }) => {
    // A workflow's own screens belong to "Workflows".
    const current = to === "/" ? path === "/" || path.startsWith("/workflows") : path.startsWith(to);
    return (
      <Link
        key={to}
        to={to}
        onClick={onNavigate}
        aria-current={current ? "page" : undefined}
        className="flex h-[34px] items-center gap-2 rounded-md px-3 font-medium text-muted-foreground hover:bg-muted hover:text-foreground aria-[current=page]:bg-muted aria-[current=page]:text-foreground"
      >
        <Icon aria-hidden className="size-4" />
        {label}
      </Link>
    );
  });
}

/** Layout around every signed-in screen, and the guard that requires a session. */
export function AppShell() {
  const me = useMe();

  if (me.data) return <Shell />;
  if (me.error instanceof ApiError && me.error.status === 401) return <ToSignIn />;
  return (
    <main className="min-h-dvh">
      {me.error ? <QueryError error={me.error} onRetry={() => void me.refetch()} /> : <Loading />}
    </main>
  );
}

function ToSignIn() {
  rememberReturnTo(window.location.pathname + window.location.search);
  return <Navigate to="/signin" replace />;
}

function Shell() {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [menuOpen, setMenuOpen] = useState(false);
  const [commandsOpen, setCommandsOpen] = useState(false);

  const signOut = useCallback(async () => {
    try {
      await api.logout();
    } catch (error) {
      // An ended session is already signed out.
      if (!(error instanceof ApiError && error.status === 401)) {
        toast.error((error as Error).message);
        return;
      }
    }
    await navigate({ to: "/signin" });
    queryClient.clear();
    sessionExpired.set(false);
  }, [navigate, queryClient]);

  const commands = useMemo<Command[]>(
    () => [
      ...NAV.map(({ to, label, icon }) => ({
        id: `go:${to}`, label, icon, group: "Go to", run: () => void navigate({ to }),
      })),
      ...THEMES.map(({ value, label, icon }) => ({
        id: `theme:${value}`, label: `${label} theme`, icon, group: "Theme", run: () => setTheme(value),
      })),
      { id: "sign-out", label: "Sign out", icon: LogOutIcon, group: "Account", run: () => void signOut() },
    ],
    [navigate, signOut],
  );
  useCommands(commands);

  return (
    <div className="flex h-dvh flex-col">
      <a href="#content" className="sr-only rounded-md bg-card px-3 py-2 focus:not-sr-only focus:absolute focus:top-2 focus:left-2 focus:z-50">
        Skip to content
      </a>
      <header className="flex h-[52px] shrink-0 items-center gap-2 border-b bg-panel px-4">
        <Sheet open={menuOpen} onOpenChange={setMenuOpen}>
          <SheetTrigger asChild>
            <Button variant="ghost" size="icon" aria-label="Open navigation" className="min-[900px]:hidden">
              <MenuIcon aria-hidden />
            </Button>
          </SheetTrigger>
          <SheetContent side="left" className="gap-0">
            <SheetHeader>
              <SheetTitle>ironpipe</SheetTitle>
              <SheetDescription className="sr-only">Navigation</SheetDescription>
            </SheetHeader>
            <nav aria-label="Main" className="flex flex-col gap-1 px-2">
              <NavLinks onNavigate={() => setMenuOpen(false)} />
            </nav>
          </SheetContent>
        </Sheet>
        <Brand />
        <nav aria-label="Main" className="ml-4 hidden gap-1 min-[900px]:flex">
          <NavLinks />
        </nav>
        <div className="ml-auto flex items-center gap-1">
          <Button variant="ghost" size="icon" aria-label="Commands" title="Commands (Ctrl+K)" onClick={() => setCommandsOpen(true)}>
            <SearchIcon aria-hidden />
          </Button>
          <ThemeMenu />
          <Button variant="ghost" size="icon" aria-label="Sign out" title="Sign out" onClick={() => void signOut()}>
            <LogOutIcon aria-hidden />
          </Button>
        </div>
      </header>
      <main id="content" tabIndex={-1} className="min-h-0 flex-1 overflow-auto">
        <Outlet />
      </main>
      <CommandMenu open={commandsOpen} onOpenChange={setCommandsOpen} />
      <SessionExpiredDialog />
    </div>
  );
}
