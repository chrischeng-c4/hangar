//! Build-time versions shared by App settings and the local CLI.
use std::fmt;

#[derive(Clone, Copy, serde::Serialize)]
pub(crate) struct Version {
    pub version: &'static str,
    pub git_sha: Option<&'static str>,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.version)?;
        if let Some(sha) = self.git_sha {
            write!(f, " ({sha:.8})")?;
        }
        Ok(())
    }
}

pub(crate) const HANGAR: Version = Version {
    version: env!("CARGO_PKG_VERSION"),
    git_sha: Some(env!("HANGAR_GIT_SHA")),
};

pub(crate) const COMPONENTS: [(&str, Version); 3] = [
    (
        "Rust",
        Version {
            version: env!("HANGAR_RUST_VERSION"),
            git_sha: option_env!("HANGAR_RUST_GIT_SHA"),
        },
    ),
    (
        "Weave",
        Version {
            version: env!("HANGAR_WEAVE_VERSION"),
            git_sha: option_env!("HANGAR_WEAVE_GIT_SHA"),
        },
    ),
    (
        "Surface",
        Version {
            version: env!("HANGAR_SURFACE_VERSION"),
            git_sha: option_env!("HANGAR_SURFACE_GIT_SHA"),
        },
    ),
];
