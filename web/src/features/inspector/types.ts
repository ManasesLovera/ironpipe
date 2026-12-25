import type { ComponentType } from "react";

import type { Credential, CredentialTypeName } from "@/lib/api";

/**
 * The expression and code input. Task 26 replaces the plain fallback with this
 * interface, passed as `components.ExpressionEditor`.
 */
export interface ExpressionEditorProps {
  /** Put `id` and the ARIA props on the focusable element, so the label, hint, and error stay linked. */
  id: string;
  "aria-describedby": string | undefined;
  "aria-invalid": true | undefined;
  /** Accessible name, for rows that have no visible `<label>`. */
  "aria-label"?: string;
  value: string;
  onChange: (value: string) => void;
  onBlur: () => void;
  /** `javascript` is a whole script; `expression` is text with `{{ }}` parts. */
  language: "expression" | "javascript";
  multiline: boolean;
  /** The step being edited, to find the data of earlier steps. */
  nodeId: string;
}

/**
 * The form that creates a credential inside the picker. Task 29 passes its own as
 * `components.CredentialForm`. It is shown inside a dialog that has a title.
 */
export interface CredentialFormProps {
  /** Only credentials of this type can be chosen. */
  type: CredentialTypeName;
  /** Call after saving; the new credential is selected and the dialog closes. */
  onCreated: (credential: Credential) => void;
  onCancel: () => void;
}

export interface InspectorComponents {
  ExpressionEditor?: ComponentType<ExpressionEditorProps>;
  CredentialForm?: ComponentType<CredentialFormProps>;
}
