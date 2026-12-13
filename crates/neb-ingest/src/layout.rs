//! Freeze the same companion naming decisions for local and remote reviews.
use super::{
    capture_group, extension_role, is_video_key,
    organize::{self, DateBasis, ItemDate, TypeSplit, UnknownDate},
    DiscoveredFile, OrganizeRules, RenameMode,
};
use anyhow::Result;
use std::collections::{HashMap, HashSet};

#[derive(Eq, Hash, PartialEq)]
enum SequenceKey {
    Photo(String),
    Video(String),
}

pub(super) struct Layout<'a> {
    anchors: HashMap<String, &'a DiscoveredFile>,
    ambiguous_videos: HashSet<String>,
    sequences: HashMap<SequenceKey, usize>,
}

fn priority(key: &str) -> u8 {
    match organize::kind_folder(key) {
        "RAW" => 0,
        "VIDEO" => 2,
        _ => 1,
    }
}

impl<'a> Layout<'a> {
    pub(super) fn new(
        rules: &OrganizeRules,
        files: &'a [DiscoveredFile],
        companions: &HashSet<String>,
        warnings: &mut Vec<String>,
    ) -> Self {
        let mut layout = Self {
            anchors: HashMap::new(),
            ambiguous_videos: HashSet::new(),
            sequences: HashMap::new(),
        };
        let share_fallback = rules.rename_mode == RenameMode::DatePrefixSeq
            && rules.unknown_date == UnknownDate::ModifiedTime;
        let mut split_companions = false;
        for file in files {
            if (!share_fallback && !companions.contains(&file.key))
                || extension_role(&file.key) == "xmp"
            {
                continue;
            }
            let group = capture_group(&file.key);
            let anchor = layout.anchors.entry(group.clone()).or_insert(file);
            if companions.contains(&file.key) && anchor.key != file.key {
                split_companions |=
                    organize::kind_folder(&file.key) != organize::kind_folder(&anchor.key);
                if is_video_key(&file.key) && is_video_key(&anchor.key) {
                    layout.ambiguous_videos.insert(group.clone());
                }
            }
            if priority(&file.key) < priority(&anchor.key) {
                layout.ambiguous_videos.remove(&group);
                *anchor = file;
            }
        }
        if split_companions && rules.type_split == TypeSplit::ByKind {
            warnings.push("按类型分目录时，XMP 优先跟随 RAW，其次是其他图片、视频。只勾选 JPEG 等部分文件时，XMP 仍会写到预览中的目录。若需放在一起，请关闭按类型分目录后重新规划。".into());
        }
        if !layout.ambiguous_videos.is_empty() {
            warnings.push(format!("有 {} 组同目录同名视频无法确定 XMP 归属。不会从视频推断伴随文件日期，按序号重命名时将为 XMP 单独编号。", layout.ambiguous_videos.len()));
        }
        if rules.rename_mode == RenameMode::DatePrefixSeq {
            for file in files {
                let key = layout.sequence_key(&file.key);
                let next = layout.sequences.len() + 1;
                layout.sequences.entry(key).or_insert(next);
            }
        }
        layout
    }

    /// Still and video files sharing a camera counter are distinct captures.
    /// Only a video-only group contributes video dates to an XMP sidecar.
    pub(super) fn video_anchor(&self, key: &str) -> bool {
        self.anchors
            .get(&capture_group(key))
            .is_some_and(|anchor| is_video_key(&anchor.key))
    }

    fn sequence_key(&self, key: &str) -> SequenceKey {
        if is_video_key(key) {
            return SequenceKey::Video(key.to_owned());
        }
        let group = capture_group(key);
        if let Some(anchor) = self.anchors.get(&group) {
            if is_video_key(&anchor.key) && !self.ambiguous_videos.contains(&group) {
                return SequenceKey::Video(anchor.key.clone());
            }
        }
        SequenceKey::Photo(group)
    }

    pub(super) fn target(
        &self,
        rules: &OrganizeRules,
        file: &DiscoveredFile,
        capture_dates: &HashMap<String, (Option<String>, String)>,
        import_day: &str,
    ) -> Result<(String, String)> {
        let key = &file.key;
        let sidecar = extension_role(key) == "xmp";
        let anchor =
            if sidecar || (rules.rename_mode == RenameMode::DatePrefixSeq && !is_video_key(key)) {
                self.anchors
                    .get(&capture_group(key))
                    .copied()
                    .unwrap_or(file)
            } else {
                file
            };
        let seq = if rules.rename_mode == RenameMode::DatePrefixSeq {
            self.sequences[&self.sequence_key(key)]
        } else {
            1
        };
        let date = match rules.date_basis {
            DateBasis::Import => ItemDate {
                day: Some(import_day.to_owned()),
                source: "import_date".into(),
            },
            DateBasis::None | DateBasis::Preserve
                if rules.rename_mode != RenameMode::DatePrefixSeq =>
            {
                ItemDate {
                    day: None,
                    source: "preserved".into(),
                }
            }
            _ => {
                // Conflicting known dates remain unresolved for XMP. Never
                // choose one sibling's EXIF date merely because it sorted first.
                let (mut day, mut source) = capture_dates
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| (None, "unknown".into()));
                if sidecar && self.ambiguous_videos.contains(&capture_group(key)) {
                    day = None;
                    source = "unknown".into();
                } else if day.is_none() && rules.unknown_date == UnknownDate::ModifiedTime {
                    day = anchor.modified_day.clone();
                    source = "modified_time".into();
                }
                if rules.date_basis != DateBasis::Capture {
                    source = "preserved".into();
                }
                ItemDate { day, source }
            }
        };
        let kind = if sidecar { &anchor.key } else { key };
        let path = organize::target_path_for_kind(rules, key, kind, &date, seq)?;
        Ok((path, date.source))
    }
}
