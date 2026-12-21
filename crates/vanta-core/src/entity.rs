//! Repository entities: files and symbols.

use serde::{Deserialize, Serialize};

use crate::fingerprint::{FileFingerprint, SymbolFingerprint};
use crate::id::EntityId;

/// What kind of thing an [`EntityId`] names.
///
/// Discriminants are persisted; append only, never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EntityKind {
    File = 0,
    Symbol = 1,
    /// A named dependency domain (a subsystem or package).
    Domain = 2,
    /// A directory, kept as a node so a path can be resolved without touching
    /// the filesystem.
    Directory = 3,
}

impl EntityKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            EntityKind::File => "file",
            EntityKind::Symbol => "symbol",
            EntityKind::Domain => "domain",
            EntityKind::Directory => "directory",
        }
    }
}

/// The declaration kind of a symbol, normalised across languages.
///
/// Normalisation matters because the extractor reads six grammars: without it
/// a Go method and a Rust method are different `SymbolKind`s and neither shows
/// up in the other's queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum SymbolKind {
    Function = 0,
    Method = 1,
    Struct = 2,
    Class = 3,
    Interface = 4,
    Trait = 5,
    Enum = 6,
    TypeAlias = 7,
    Constant = 8,
    Variable = 9,
    Module = 10,
    Macro = 11,
}

impl SymbolKind {
    /// Every kind, in ordinal order.
    ///
    /// The counterpart to [`SymbolKind::as_str`] for a caller that has a
    /// *spelling* and needs the value back — reading a persisted partition back
    /// into this build, say. Without it the only way to invert `as_str` is a
    /// `match` on a string, which is a second copy of this list to forget to
    /// update the day a kind is added.
    pub const ALL: [SymbolKind; 12] = [
        SymbolKind::Function,
        SymbolKind::Method,
        SymbolKind::Struct,
        SymbolKind::Class,
        SymbolKind::Interface,
        SymbolKind::Trait,
        SymbolKind::Enum,
        SymbolKind::TypeAlias,
        SymbolKind::Constant,
        SymbolKind::Variable,
        SymbolKind::Module,
        SymbolKind::Macro,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Method => "method",
            SymbolKind::Struct => "struct",
            SymbolKind::Class => "class",
            SymbolKind::Interface => "interface",
            SymbolKind::Trait => "trait",
            SymbolKind::Enum => "enum",
            SymbolKind::TypeAlias => "type_alias",
            SymbolKind::Constant => "constant",
            SymbolKind::Variable => "variable",
            SymbolKind::Module => "module",
            SymbolKind::Macro => "macro",
        }
    }

    /// Whether this declaration is callable.
    pub const fn is_callable(self) -> bool {
        matches!(
            self,
            SymbolKind::Function | SymbolKind::Method | SymbolKind::Macro
        )
    }

    /// Whether this declaration can appear in a type position, and so be the
    /// target of a `TypeUsers` edge.
    pub const fn is_type(self) -> bool {
        matches!(
            self,
            SymbolKind::Struct
                | SymbolKind::Class
                | SymbolKind::Interface
                | SymbolKind::Trait
                | SymbolKind::Enum
                | SymbolKind::TypeAlias
        )
    }
}

/// A source file as VANTA knows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntity {
    pub id: EntityId,
    /// Repository-relative, forward-slashed. The on-disk path is not stored
    /// because it changes when the project moves, and every consumer wants the
    /// relative form.
    pub path: String,
    pub language: String,
    pub size: u64,
    /// Modification time in milliseconds, used only to short-circuit a stat.
    pub modified_ms: u64,
    pub fingerprint: FileFingerprint,
}

impl FileEntity {
    pub fn new(id: EntityId, path: impl Into<String>, language: impl Into<String>) -> Self {
        FileEntity {
            id,
            path: path.into(),
            language: language.into(),
            size: 0,
            modified_ms: 0,
            fingerprint: FileFingerprint::EMPTY,
        }
    }
}

/// A declaration as VANTA knows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolEntity {
    pub id: EntityId,
    pub file: EntityId,
    pub name: String,
    /// Fully qualified, e.g. `Server.Serve`. This is the resolution key.
    pub qualified_name: String,
    pub kind: SymbolKind,
    /// The enclosing declaration, if any. Containment is what makes a change
    /// to a method reach the type that contains it.
    pub container: Option<EntityId>,
    /// 1-based inclusive span.
    pub start_line: u32,
    pub end_line: u32,
    pub fingerprint: SymbolFingerprint,
}

impl SymbolEntity {
    pub fn new(
        id: EntityId,
        file: EntityId,
        name: impl Into<String>,
        kind: SymbolKind,
        start_line: u32,
        end_line: u32,
    ) -> Self {
        let name = name.into();
        SymbolEntity {
            id,
            file,
            qualified_name: name.clone(),
            name,
            kind,
            container: None,
            start_line,
            end_line,
            fingerprint: SymbolFingerprint::UNCOMPUTED,
        }
    }

    /// Whether this declaration's body overlaps the given line. Used to
    /// attribute a reference to the declaration that contains it.
    ///
    /// Inclusive on both ends: two adjacent declarations sharing a boundary line
    /// would otherwise both claim every reference on it.
    pub fn spans_line(&self, line: u32) -> bool {
        line >= self.start_line && line <= self.end_line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(start: u32, end: u32) -> SymbolEntity {
        SymbolEntity::new(
            EntityId::new(0, 1),
            EntityId::new(0, 100),
            "f",
            SymbolKind::Function,
            start,
            end,
        )
    }

    #[test]
    fn line_spans_are_inclusive_at_both_ends() {
        let s = sym(10, 20);
        assert!(s.spans_line(10));
        assert!(s.spans_line(15));
        assert!(s.spans_line(20));
        assert!(!s.spans_line(9));
        assert!(!s.spans_line(21));
    }

    #[test]
    fn qualified_name_defaults_to_the_bare_name() {
        let s = sym(1, 2);
        assert_eq!(s.qualified_name, s.name);
    }

    #[test]
    fn type_kinds_are_the_ones_that_can_be_type_used() {
        for k in [
            SymbolKind::Struct,
            SymbolKind::Interface,
            SymbolKind::Trait,
            SymbolKind::Enum,
        ] {
            assert!(k.is_type(), "{} should be a type", k.as_str());
        }
        assert!(!SymbolKind::Function.is_type());
    }

    #[test]
    fn only_functions_and_methods_are_callable() {
        assert!(SymbolKind::Function.is_callable());
        assert!(SymbolKind::Method.is_callable());
        assert!(!SymbolKind::Struct.is_callable());
    }

    #[test]
    fn kind_names_are_unique() {
        let all = [
            SymbolKind::Function,
            SymbolKind::Method,
            SymbolKind::Struct,
            SymbolKind::Class,
            SymbolKind::Interface,
            SymbolKind::Trait,
            SymbolKind::Enum,
            SymbolKind::TypeAlias,
            SymbolKind::Constant,
            SymbolKind::Variable,
            SymbolKind::Module,
            SymbolKind::Macro,
        ];
        let mut names: Vec<&str> = all.iter().map(|k| k.as_str()).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
    }
}
