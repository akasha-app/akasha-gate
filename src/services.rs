//! The services this build has code for.

use akasha_gate_connector::service::Connector;
use akasha_gate_connector_described as described;
use akasha_gate_connector_github::GitHub;
use akasha_gate_connector_slack::Slack;
use std::sync::Arc;

pub fn connectors() -> Vec<Arc<dyn Connector>> {
    let coded: [Arc<dyn Connector>; 2] = [Arc::new(Slack::default()), Arc::new(GitHub::default())];
    let described = described::all().into_iter().map(|one| Arc::new(one) as _);
    coded.into_iter().chain(described).collect()
}
