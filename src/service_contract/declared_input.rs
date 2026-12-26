//! Immutable input values embedded by the declarative compiler.
#[derive(Clone, Debug, PartialEq)]
pub enum Argument {
    /// A string argument.
    Text(&'static str),
    /// Signed integer argument.
    Integer(i64),
    /// An unsigned integer above the signed range.
    Unsigned(u64),
    /// Floating-point argument.
    Number(f64),
    /// Boolean argument.
    Boolean(bool),
}

/// File-part discriminator from the shared input grammar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaKind {
    Image,
    Audio,
    Document,
    File,
}

/// A single part of an ordered message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// Literal or file-sourced text.
    Text(&'static str),
    /// Media or document bytes, resolved at build time.
    File {
        kind: MediaKind,
        filename: &'static str,
        bytes: &'static [u8],
    },
}

/// A heterogeneous corpus accepted by an explicitly registered input adapter.
#[derive(Clone, Debug, PartialEq)]
pub enum DeclaredInput {
    /// One scalar.
    Scalar(Argument),
    /// Positional arguments in source order.
    Arguments(&'static [Argument]),
    /// A file or an ordered sequence of message parts.
    Message(&'static [Part]),
}
