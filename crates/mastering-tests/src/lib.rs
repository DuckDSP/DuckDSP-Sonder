//! Non-regression corpus (ADR 0004 É5).
//!
//! Deterministic synthetic signals ([`signals`]) rendered through
//! reference states ([`corpus`]); each render is compared with its
//! expected fingerprint ([`fingerprint`]): É3 metrics within 0.001 dB on
//! every platform, and the exact sample hash where one is recorded.
//!
//! `cargo test -p mastering-tests` runs the check; `sonder-corpus
//! --bless` records new expected values after an intended change.

pub mod corpus;
pub mod fingerprint;
pub mod signals;

pub use corpus::{Case, cases};
pub use fingerprint::{Fingerprint, Verdict};
