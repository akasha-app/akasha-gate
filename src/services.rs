//! The services this build has code for.

use akasha_gate_connector::service::Connector;
use akasha_gate_connector_github::GitHub;
use akasha_gate_connector_slack::Slack;
use std::sync::Arc;

pub fn connectors() -> Vec<Arc<dyn Connector>> {
    vec![Arc::new(Slack::default()), Arc::new(GitHub::default())]
}
