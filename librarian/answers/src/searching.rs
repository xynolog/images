//! What the two searches have in common: what they read by.

/// What a search reads by: each a reference to what the binary hands over.
pub struct Sources<'a, G, R, V, E, P, D> {
    pub graph: &'a G,
    pub record: &'a R,
    pub vectors: &'a V,
    pub embedding: &'a E,
    /// What names the principals of the reply.
    pub profiles: &'a P,
    /// What counts a search that went without something.
    pub degraded: &'a D,
}
