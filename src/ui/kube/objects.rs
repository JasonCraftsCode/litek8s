use super::resources::Resource;
use super::table::Health;

/// An object the UI acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjRef {
    pub res: Resource,
    pub ns: String,
    pub name: String,
}

impl ObjRef {
    pub fn label(&self) -> String {
        let k = self.res.short.first().cloned().unwrap_or_else(|| self.res.singular.clone());
        if self.ns.is_empty() { format!("{k}/{}", self.name) } else { format!("{k}/{}/{}", self.ns, self.name) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Propagation {
    Background,
    Foreground,
    Orphan,
}

impl Propagation {
    pub fn next(self) -> Propagation {
        match self {
            Propagation::Background => Propagation::Foreground,
            Propagation::Foreground => Propagation::Orphan,
            Propagation::Orphan => Propagation::Background,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Propagation::Background => "Background",
            Propagation::Foreground => "Foreground",
            Propagation::Orphan => "Orphan",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContainerInfo {
    pub name: String,
    /// `init`, `ephemeral` or empty.
    pub kind: String,
    pub running: bool,
}

/// A node of an xray tree.
#[derive(Debug, Clone, PartialEq)]
pub struct XNode {
    pub depth: u8,
    pub kind: String,
    pub name: String,
    pub status: String,
    pub health: Health,
    /// What the actions act on (none for containers).
    pub obj: Option<ObjRef>,
    /// The pod of a container node.
    pub container_of: Option<(String, String)>,
}
