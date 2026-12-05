//! The chat LLM provider shared by the translator, the curator and web summaries, with a
//! live switch (`llm.active` in Operations). A call takes `current()` once at its start, so
//! a switch during a call does not mix providers.

use crate::config::ProviderCfg;
use std::sync::{Arc, RwLock};

pub struct Llm {
    inner: RwLock<(String, Arc<ProviderCfg>)>,
}

impl Llm {
    pub fn new(name: &str, p: ProviderCfg) -> Arc<Llm> {
        Arc::new(Llm {
            inner: RwLock::new((name.to_string(), Arc::new(p))),
        })
    }

    /// The provider for one call (a snapshot).
    pub fn current(&self) -> Arc<ProviderCfg> {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }

    /// Name of the active provider.
    pub fn active(&self) -> String {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone()
    }

    pub fn set(&self, name: &str, p: ProviderCfg) {
        *self.inner.write().unwrap_or_else(|e| e.into_inner()) = (name.to_string(), Arc::new(p));
    }
}
