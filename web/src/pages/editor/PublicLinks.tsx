import { ExternalLinkIcon, GlobeIcon } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { WorkflowNode } from "@/lib/api/types";

export interface PublicLink {
  nodeId: string;
  kind: "form" | "chat";
  label: string;
  path: string;
  url: string;
}

export function publicLinks(nodes: readonly WorkflowNode[]): PublicLink[] {
  const links: PublicLink[] = [];
  for (const node of nodes) {
    const kind = node.type === "trigger.form" ? "form" : node.type === "trigger.chat" ? "chat" : null;
    if (!kind) continue;
    const raw = node.params.path;
    const path = typeof raw === "string" ? raw.trim().replace(/^\/+|\/+$/g, "") : "";
    if (!path) continue;
    const encoded = path.split("/").map(encodeURIComponent).join("/");
    links.push({
      nodeId: node.id,
      kind,
      label: node.name,
      path,
      url: `/${kind}/${encoded}`,
    });
  }
  return links;
}

export function PublicLinkAnchor({ link, className }: { link: PublicLink; className?: string }) {
  return (
    <a href={link.url} target="_blank" rel="noreferrer" className={className}>
      Open public {link.kind} page for {link.label}
      <ExternalLinkIcon aria-hidden className="size-3.5" />
    </a>
  );
}

export function PublicLinksMenu({ nodes }: { nodes: readonly WorkflowNode[] }) {
  const links = publicLinks(nodes);
  if (links.length === 0) return null;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="sm" aria-label="Public pages">
          <GlobeIcon aria-hidden />
          <span className="hidden xl:inline">Public pages</span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-72">
        <DropdownMenuLabel>Public pages</DropdownMenuLabel>
        {links.map((link) => (
          <DropdownMenuItem key={link.nodeId} asChild>
            <a href={link.url} target="_blank" rel="noreferrer">
              <ExternalLinkIcon aria-hidden />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate">
                  {link.kind === "chat" ? "Chat page" : "Form page"} · {link.label}
                </span>
                <span className="truncate font-mono text-xs text-muted-foreground">{link.url}</span>
              </span>
            </a>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
