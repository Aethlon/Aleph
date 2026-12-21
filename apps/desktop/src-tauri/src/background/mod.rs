//! Background job orchestration (opencode background-job.ts semantics, made
//! durable): start / list / status / cancel of long-running tasks that stream
//! progress over the event bus.

pub mod jobs;

pub mod shell;
