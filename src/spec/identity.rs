//! Identity of a measured service and its input corpus.

use sha2::{Digest, Sha256};

use crate::service_contract::ServiceContract;

/// Hashes a multiset of input keys. Sort before encoding, retaining duplicates.
pub fn corpus<C: ServiceContract>(contract: &C, inputs: &[C::Input]) -> Option<String> {
    let mut keys: Vec<String> = inputs
        .iter()
        .map(|input| contract.baseline_input_key(input))
        .collect::<Option<_>>()?;
    keys.sort();
    let entries: Vec<_> = keys
        .iter()
        .map(|key| serde_json::to_string(key).expect("string encodes"))
        .collect();
    let document = format!("[{}]", entries.join(", "));
    Some(format!("{:x}", Sha256::digest(document.as_bytes())))
}
