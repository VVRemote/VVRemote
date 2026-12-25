//! Unified Clean-Room Control Message & Error Re-Export Surface (`messages.rs`),
//! re-exporting all VSP/1 v1.2 control frames, `NOTICE_SET_PRIVACY_CURTAIN = 7`,
//! `CONNECT_ERR_SELF_LOOPBACK = -409`, and `VibeError` from `crate::protocol`.

pub use crate::protocol::*;
