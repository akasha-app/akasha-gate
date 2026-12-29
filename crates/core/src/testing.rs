//! What only tests ask of the centre.

use crate::hook::{Ended, Waiting};

/// Ends a question as Gate does when it waits no longer for the answer.
pub fn end(wait: &Waiting, why: Ended) {
    wait.end(why);
}
