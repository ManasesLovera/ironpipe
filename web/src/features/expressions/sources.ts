import { createContext } from "react";

/**
 * Optional data sources for the editors. By default the workflow is read from
 * the `/workflows/$workflowId` route and its newest run that contains the step
 * is used. Hosts and tests can override either value here.
 */
export interface ExpressionSources {
  /** Workflow whose steps and newest run supply suggestions and previews. */
  workflowId?: string;
  /** Run to preview against instead of the newest one containing the step. */
  runId?: string;
}

export const ExpressionSourcesContext = createContext<ExpressionSources>({});
