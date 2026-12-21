pub mod web_search;

pub use web_search::{
    execute_web_search, execute_web_search_with_options, format_search_report_for_agent,
    SearchOptions, SearchReport, SearchResultEntry,
};
