//! Why the worker's work at a knowledge base ended, where it was not told to
//! stop (WORKER-SERVICE.md § Knowledge bases).

/// Each carries why, in words for whoever runs the service. They hold
/// nothing of the key or of a token, and no body an issuer or a gateway
/// answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unserved {
    /// The knowledge base refused the worker, and stays refused until the
    /// service is started again (R2).
    Refused(String),
    /// Trouble there, after which the knowledge base is started again (R3).
    Trouble(String),
}
