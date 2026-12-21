pub mod nf {
    pub const GIT_BRANCH: &str = "";
    pub const GIT_COMMIT: &str = "";
    pub const DOCKER: &str = "󰡨";
}

pub struct IconMarker {
    pub glyph: &'static str,
}

pub fn icon_for_entry(_name: &str, is_dir: bool) -> IconMarker {
    if is_dir {
        IconMarker { glyph: "📁" }
    } else {
        IconMarker { glyph: "📄" }
    }
}
