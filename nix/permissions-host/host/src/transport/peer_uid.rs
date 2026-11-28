use crate::HostError;

pub(crate) fn check_peer_uids(real: u32, effective: u32, expected: u32) -> Result<(), HostError> {
    if real != expected || effective != expected { return Err(HostError::new("caller-denied", "Caller real and effective UIDs must match host")); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn public_peer_requires_both_kernel_uids() {
        assert!(check_peer_uids(501, 501, 501).is_ok());
        for (real, effective) in [(0, 501), (501, 0), (0, 0)] {
            assert_eq!(check_peer_uids(real, effective, 501).unwrap_err().code, "caller-denied");
        }
    }
}
