/// What should be shown in Discord. Produced by the aggregator, consumed by the publisher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    pub details: Option<String>,
    pub state: Option<String>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub small_image: Option<String>,
    pub small_text: Option<String>,
    pub start_unix_ms: i64,
}
