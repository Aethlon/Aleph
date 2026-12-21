// Re-export shim: the command registry now lives in `packages/commands`.
//
// Every call site keeps importing this path unchanged; the implementation and
// its types are owned by `../../packages/commands/commandRegistry`.
export * from '../../packages/commands/commandRegistry';
