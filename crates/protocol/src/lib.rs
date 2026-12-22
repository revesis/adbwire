//! Offline control-plane rules. No wire codec, socket or ADB payload handling.
pub mod session;

pub const VERSION: u16 = 1;
pub const MAX_CONTROL_BYTES: u32 = 16 * 1024;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    #[error("unsupported control protocol version")]
    Version,
    #[error("invalid control message size")]
    Size,
}

/// Validate metadata before allocating a control body, never an ADB stream.
pub fn control_size(version: u16, declared: u32) -> Result<usize, ControlError> {
    if version != VERSION {
        return Err(ControlError::Version);
    }
    if !(1..=MAX_CONTROL_BYTES).contains(&declared) {
        return Err(ControlError::Size);
    }
    Ok(declared as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_before_allocation() {
        for version in [0, 2, u16::MAX] {
            assert_eq!(control_size(version, 1), Err(ControlError::Version));
        }
        for size in [0, MAX_CONTROL_BYTES + 1, u32::MAX] {
            assert_eq!(control_size(VERSION, size), Err(ControlError::Size));
        }
        for size in [1, MAX_CONTROL_BYTES] {
            assert_eq!(control_size(VERSION, size), Ok(size as usize));
        }
    }
}
