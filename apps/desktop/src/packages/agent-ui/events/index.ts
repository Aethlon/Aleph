/**
 * Runtime event projection: typed view model, parser and grouping.
 *
 * Consumed by the bounded runtime-event store and the shared
 * `RuntimeTimeline` component (ADE conversation + IDE transcript).
 */

export * from './types';
export {
  RUNTIME_NAMESPACES,
  RUNTIME_KIND_ALIASES,
  isRuntimeKind,
  jsonSafe,
  normalizeRuntimeKind,
  parseRuntimeEnvelope,
  parseRuntimeEvent,
  runtimeFamilyOf,
  runtimeNamespaceOf,
} from './parse';
export {
  RUNTIME_FILTERS,
  filterRuntimeGroups,
  groupRuntimeEvents,
  runtimeEventCount,
  runtimeFilterChips,
} from './group';
