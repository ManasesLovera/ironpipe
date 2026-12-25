/**
 * Expression and code editors for the step inspector.
 *
 * ```tsx
 * import { ExpressionEditor } from "@/features/expressions";
 * <Inspector ... components={{ ExpressionEditor }} />
 * ```
 *
 * The CodeMirror code and its styles load in a separate chunk the first time a
 * field renders. Pure helpers are exported for tests and other views.
 */
export { DATA_VARIABLES, filterSuggestions, suggestionsFor, wantsSuggestions, type Suggestion, type SuggestionSources } from "./completions";
export { ExpressionEditor } from "./ExpressionEditor";
export {
  fieldExpression, fieldsOf, formatPath, parseDraggedPath, pathToExpression, planInsertion, planScriptInsertion,
  type FieldInfo, type PathSegment,
} from "./paths";
export { earlierSteps } from "./steps";
export { ExpressionSourcesContext, type ExpressionSources } from "./sources";
export { EMPTY_MESSAGE, expressionAt, parseTemplate, pathToken, UNCLOSED_MESSAGE, type ExpressionSegment, type ParsedTemplate, type TemplateError, type TemplatePart } from "./template";
