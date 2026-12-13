//! A review sidecar must select the same catalog as the desktop, even when
//! opened from an unrelated terminal with the production environment.
use super::{error, CliResult, REVIEW_IDENTIFIER};
use std::path::PathBuf;

pub(super) fn data_dir(explicit: Option<PathBuf>) -> CliResult<PathBuf> {
    let path = select(
        explicit,
        REVIEW_IDENTIFIER,
        std::env::var_os("NEBULUME_DATA_DIR").map(PathBuf::from),
        dirs::data_local_dir,
    )?;
    std::path::absolute(path)
        .map_err(|e| error("E_IO", format!("Cannot resolve catalog directory: {e}")))
}

fn select(
    explicit: Option<PathBuf>,
    review: Option<&str>,
    inherited: Option<PathBuf>,
    local_dir: impl FnOnce() -> Option<PathBuf>,
) -> CliResult<PathBuf> {
    let path = match (explicit, review) {
        (Some(path), _) => Some(path),
        (None, Some(id)) => {
            if !id
                .strip_prefix("app.nebulume.review.")
                .is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_digit())
                })
            {
                return Err(error("E_INVALID", "Invalid review build identifier"));
            }
            local_dir().map(|root| root.join(id))
        }
        (None, None) => {
            inherited.or_else(|| local_dir().map(|root| root.join("app.nebulume.desktop")))
        }
    };
    path.filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| {
            error(
                "E_INVALID",
                "Provide a non-empty catalog path with --data-dir",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REVIEW: &str = "app.nebulume.review.20261212";

    #[test]
    fn review_ignores_inherited_catalog_and_accepts_an_explicit_override() {
        let inherited = || Some(PathBuf::from("real-catalog"));
        let local = || Some(PathBuf::from("local"));
        assert_eq!(
            select(None, Some(REVIEW), inherited(), local).unwrap(),
            PathBuf::from("local").join(REVIEW)
        );
        assert_eq!(
            select(Some("chosen".into()), Some(REVIEW), inherited(), || None).unwrap(),
            PathBuf::from("chosen")
        );
        assert!(select(None, Some(REVIEW), inherited(), || None).is_err());
        assert!(select(Some(PathBuf::new()), Some(REVIEW), inherited(), local).is_err());
    }

    #[test]
    fn invalid_review_identifiers_never_fall_back_to_production() {
        for id in [
            "",
            "app.nebulume.desktop",
            "app.nebulume.review.",
            "app.nebulume.review.1/../..",
            r"app.nebulume.review.1\..\..",
        ] {
            assert!(select(None, Some(id), Some("real-catalog".into()), || Some(
                "local".into()
            ))
            .is_err());
        }
    }

    #[test]
    fn normal_build_keeps_explicit_environment_and_platform_precedence() {
        let inherited = || Some(PathBuf::from("from-env"));
        let local = || Some(PathBuf::from("local"));
        assert_eq!(
            select(Some("chosen".into()), None, inherited(), local).unwrap(),
            PathBuf::from("chosen")
        );
        assert_eq!(
            select(None, None, inherited(), local).unwrap(),
            PathBuf::from("from-env")
        );
        assert_eq!(
            select(None, None, None, local).unwrap(),
            PathBuf::from("local").join("app.nebulume.desktop")
        );
        assert!(select(None, None, Some(PathBuf::new()), local).is_err());
    }
}
