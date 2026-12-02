//! rustmad fetch: one download queue for the whole project. Components ask over MQTT for
//! a download (`curl`, one at a time) or for a turn on the channel; the task state comes
//! back as a retained MQTT message.

pub mod config;
pub mod curl;
pub mod queue;
pub mod runner;
pub mod store;
pub mod task;
