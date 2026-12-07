//! Production-owned bundled sources, embedded in the signed host executable.
//! Inspection and staging never run an interpreter or approve/enable a package.
use crate::{ImportPreview, PackageError, bundle};
use std::collections::BTreeMap;

type EmbeddedPackage = (
    &'static str,
    &'static [u8],
    &'static [(&'static str, &'static [u8])],
);

macro_rules! package {
    ($name:literal) => {
        (
            concat!("example.", $name),
            include_bytes!(concat!(
                "../../../../docs/extensions/examples/",
                $name,
                "/extension.json"
            ))
            .as_slice(),
            &[
                (
                    "main.py",
                    include_bytes!(concat!(
                        "../../../../docs/extensions/examples/",
                        $name,
                        "/main.py"
                    ))
                    .as_slice(),
                ),
                (
                    "protocol.py",
                    include_bytes!(concat!(
                        "../../../../docs/extensions/examples/",
                        $name,
                        "/protocol.py"
                    ))
                    .as_slice(),
                ),
                (
                    "test_main.py",
                    include_bytes!(concat!(
                        "../../../../docs/extensions/examples/",
                        $name,
                        "/test_main.py"
                    ))
                    .as_slice(),
                ),
                (
                    "README.md",
                    include_bytes!(concat!(
                        "../../../../docs/extensions/examples/",
                        $name,
                        "/README.md"
                    ))
                    .as_slice(),
                ),
            ],
        )
    };
}

pub const WORKFLOW_STARTERS_PACKAGE_ID: &str = "example.workflow-starters";
const WORKFLOW_STARTERS_MANIFEST: &[u8] =
    include_bytes!("../../../../docs/extensions/examples/workflow-starters/extension.json")
        .as_slice();
const WORKFLOW_STARTERS_README: &str =
    include_str!("../../../../docs/extensions/examples/workflow-starters/README.md");

const PACKAGES: [EmbeddedPackage; 4] = [
    package!("github-public-proxy"),
    package!("download-link-list"),
    package!("clipboard-text-tools"),
    (
        WORKFLOW_STARTERS_PACKAGE_ID,
        WORKFLOW_STARTERS_MANIFEST,
        &[],
    ),
];

fn preview_from_embedded(
    (id, manifest_bytes, files): &EmbeddedPackage,
) -> Result<ImportPreview, PackageError> {
    let manifest = crate::strict_json::manifest(manifest_bytes)?;
    manifest.validate()?;
    let code_files = files
        .iter()
        .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
        .collect::<BTreeMap<_, _>>();
    if manifest.id != *id
        || manifest.files.len() != code_files.len()
        || manifest
            .files
            .iter()
            .any(|name| !code_files.contains_key(name))
    {
        return Err(PackageError::InvalidManifest);
    }
    let preview = ImportPreview {
        content_hash: bundle::combined_hash(&manifest, &bundle::file_hashes(&code_files))?,
        manifest,
        code_files,
        code_directory: None,
        staged: false,
    };
    preview.validate_preview()?;
    Ok(preview)
}

/// Exact compiled sources, not paths under the development checkout or an online catalog.
/// Callers still use the normal immutable stage and disabled/untrusted registry import.
pub fn bundled_previews() -> Result<Vec<ImportPreview>, PackageError> {
    PACKAGES.iter().map(preview_from_embedded).collect()
}

/// Returns the built-in no-code workflow starters package preview directly.
pub fn bundled_workflow_starter_preview() -> Result<ImportPreview, PackageError> {
    preview_from_embedded(&(
        WORKFLOW_STARTERS_PACKAGE_ID,
        WORKFLOW_STARTERS_MANIFEST,
        &[],
    ))
}

/// Returns the embedded README overview for `example.workflow-starters`.
pub fn bundled_workflow_starter_readme() -> &'static str {
    WORKFLOW_STARTERS_README
}
