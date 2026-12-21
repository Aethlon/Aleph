use super::execution_context::ExecutionContext;
use super::graphs::DbSymbol;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::OnceLock;

pub struct RetrievalCache {
    // Hot Cache: symbols and open files recently accessed
    pub hot_symbols: Mutex<HashMap<String, DbSymbol>>,

    // Warm Cache: recently retrieved file summaries and graph traversals
    pub warm_summaries: Mutex<HashMap<String, String>>,
    pub warm_traversals: Mutex<HashMap<String, ExecutionContext>>,
}

static CACHE: OnceLock<RetrievalCache> = OnceLock::new();

pub fn get_cache() -> &'static RetrievalCache {
    CACHE.get_or_init(|| RetrievalCache {
        hot_symbols: Mutex::new(HashMap::new()),
        warm_summaries: Mutex::new(HashMap::new()),
        warm_traversals: Mutex::new(HashMap::new()),
    })
}

impl RetrievalCache {
    pub fn clear(&self) {
        self.hot_symbols.lock().clear();
        self.warm_summaries.lock().clear();
        self.warm_traversals.lock().clear();
    }
}
