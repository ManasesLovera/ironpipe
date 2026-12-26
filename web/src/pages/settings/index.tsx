import { PageHeader } from "@/components/ui/page-header";

import { AboutSection } from "./AboutSection";
import { AccountSettings } from "./AccountSettings";
import { AppearanceSettings } from "./AppearanceSettings";
import { GeneralSettings } from "./GeneralSettings";
import { PasswordSettings } from "./PasswordSettings";
import { SessionsSettings } from "./SessionsSettings";
import { TokensSettings } from "./TokensSettings";

export function SettingsPage() {
  return (
    <div className="mx-auto max-w-4xl px-4 py-8">
      <PageHeader
        title="Settings"
        description="Server preferences, your account, and API access."
      />
      <div className="flex flex-col gap-8">
        <AccountSettings />
        <GeneralSettings />
        <AppearanceSettings />
        <PasswordSettings />
        <SessionsSettings />
        <TokensSettings />
        <AboutSection />
      </div>
    </div>
  );
}
